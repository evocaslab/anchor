//! The worker loop of the job queue (feature `jobs`): claim, run the [`Handler`] of the job's kind, keep the lease
//! and the heartbeat alive while it runs, record the outcome, and on a stop signal finish or release the running job.

use std::future::Future;
use std::pin::{Pin, pin};
use std::time::Duration;

use sqlx::PgPool;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval, sleep, timeout};

use crate::error::DbError;
use crate::jobs::{self, AfterFailure, Backoff, Job, JobError};

/// The shortest lease [`run_worker`] accepts: it renews every third of it.
const MIN_LEASE: Duration = Duration::from_millis(3);

/// The future of one handler run; boxed, so that handlers of different kinds share one list.
pub type HandlerFuture<'a> = Pin<Box<dyn Future<Output = Result<(), JobError>> + Send + 'a>>;

/// Runs one kind of job.
///
/// A job may run more than once (an expired lease, a retry after a failure that happened after the effect), so the
/// effect must be idempotent: key it by the job's id or a key in the payload. The future is dropped when the lease is
/// lost (also when it runs out because the database cannot be reached) or the grace period of a stop runs out, and it
/// must not block its thread, or the lease is not renewed. A panic is not caught: it ends [`run_worker`], and the job
/// comes back when its lease expires.
pub trait Handler: Send + Sync {
    /// The `kind` this handler serves.
    fn kind(&self) -> &'static str;
    /// Does the work of `job`.
    fn run<'a>(&'a self, pool: &'a PgPool, job: &'a Job) -> HandlerFuture<'a>;
}

/// Identity and timings of [`run_worker`].
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Unique per running process (for example host name and process id).
    pub worker_id: String,
    /// How long a claim holds a job; renewed every third of this while the handler runs.
    pub lease: Duration,
    /// Pause when no job is due.
    pub poll: Duration,
    /// Heartbeat period.
    pub beat: Duration,
    /// After a stop signal, how long the running job may still finish before it is released.
    pub grace: Duration,
    /// Delay between the tries of a failing job.
    pub backoff: Backoff,
}

impl WorkerConfig {
    /// Lease 5 min, poll 2 s, heartbeat 10 s, grace 8 s (inside Docker's 10 s stop timeout), [`Backoff::default`].
    #[must_use]
    pub fn new(worker_id: impl Into<String>) -> Self {
        Self {
            worker_id: worker_id.into(),
            lease: Duration::from_secs(300),
            poll: Duration::from_secs(2),
            beat: Duration::from_secs(10),
            grace: Duration::from_secs(8),
            backoff: Backoff::default(),
        }
    }

    fn check(&self) -> Result<(), DbError> {
        if self.worker_id.is_empty() {
            return Err(DbError::Config("the worker id is empty".to_owned()));
        }
        if self.lease < MIN_LEASE || self.beat.is_zero() || self.poll.is_zero() {
            return Err(DbError::Config(
                "the worker's lease, heartbeat and poll periods must be longer than zero"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

/// How a handler run ended.
enum Outcome {
    Finished(Result<(), JobError>),
    LeaseLost,
    /// A stop signal, and the grace period ran out.
    Interrupted,
}

/// Claims and runs jobs of the handlers' kinds, one at a time, until `stop` completes. The running job then has
/// `grace` to finish before it is released. Run several workers (tasks or processes, each with its own id) for
/// parallel work.
///
/// # Errors
/// [`DbError::Config`] for no handlers, two handlers of one kind or unusable timings, and a database error when the
/// first heartbeat fails. Later database errors are logged and retried: an outcome that cannot be recorded comes back with the lease.
pub async fn run_worker(
    pool: &PgPool,
    handlers: &[Box<dyn Handler>],
    config: &WorkerConfig,
    stop: impl Future<Output = ()>,
) -> Result<(), DbError> {
    config.check()?;
    if handlers.is_empty() {
        return Err(DbError::Config("the worker has no handler".to_owned()));
    }
    let kinds: Vec<&str> = handlers.iter().map(|handler| handler.kind()).collect();
    for (index, kind) in kinds.iter().enumerate() {
        if kinds.iter().take(index).any(|earlier| earlier == kind) {
            return Err(DbError::Config(format!(
                "two handlers run jobs of the kind {kind:?}: give each handler its own kind"
            )));
        }
    }
    let worker = config.worker_id.as_str();
    let mut stop = pin!(stop);
    jobs::heartbeat(pool, worker).await?;
    tracing::info!(worker, "worker started");
    let mut beat = interval(config.beat);
    beat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut stopping = false;
    while !stopping {
        // A stop that is already due is seen before more work is taken, however busy the queue is.
        tokio::select! {
            biased;
            () = &mut stop => break,
            () = std::future::ready(()) => {}
        }
        let Some(job) = claim_logged(pool, config, &kinds).await else {
            stopping = wait_idle(pool, config, stop.as_mut(), &mut beat).await;
            continue;
        };
        let outcome = run_one(
            pool,
            config,
            handlers,
            &job,
            stop.as_mut(),
            &mut beat,
            &mut stopping,
        )
        .await;
        settle(pool, config, &job, outcome).await;
    }
    forget_logged(pool, worker).await;
    Ok(())
}

/// Removes the heartbeat row of a worker that stops.
async fn forget_logged(pool: &PgPool, worker: &str) {
    if let Err(error) = jobs::forget_worker(pool, worker).await {
        tracing::warn!(%error, "heartbeat row not removed");
    }
    tracing::info!(worker, "worker stopped");
}

/// Claims the next due job; a failed claim is logged and counts as none.
async fn claim_logged(pool: &PgPool, config: &WorkerConfig, kinds: &[&str]) -> Option<Job> {
    let job = jobs::claim(pool, &config.worker_id, config.lease, kinds)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "claim failed");
            None
        })?;
    tracing::info!(job = job.id, kind = %job.kind, attempt = job.attempts, "job claimed");
    Some(job)
}

/// Waits for the next poll, beating meanwhile; returns whether `stop` fired.
async fn wait_idle(
    pool: &PgPool,
    config: &WorkerConfig,
    stop: Pin<&mut impl Future<Output = ()>>,
    beat: &mut Interval,
) -> bool {
    tokio::select! {
        () = stop => return true,
        _ = beat.tick() => beat_logged(pool, &config.worker_id).await,
        () = sleep(config.poll) => {}
    }
    false
}

/// Runs the handler of `job` beside its lease. A `stop` sets `stopping` and starts the grace period; once it has, the
/// caller must not poll `stop` again.
async fn run_one(
    pool: &PgPool,
    config: &WorkerConfig,
    handlers: &[Box<dyn Handler>],
    job: &Job,
    stop: Pin<&mut impl Future<Output = ()>>,
    beat: &mut Interval,
    stopping: &mut bool,
) -> Outcome {
    let handler = handlers.iter().find(|handler| handler.kind() == job.kind);
    let mut work: HandlerFuture<'_> = match handler {
        Some(handler) => handler.run(pool, job),
        // `claim` asks only for the handlers' kinds.
        None => Box::pin(std::future::ready(Err(JobError::Permanent(
            "no handler for this kind".to_owned(),
        )))),
    };
    let drained = pin!(async {
        stop.await;
        *stopping = true;
        sleep(config.grace).await;
    });
    // Polled beside the handler, not between its polls: a slow renewal never pauses the work.
    let lost = pin!(keep_lease(pool, config, job.id, beat));
    tokio::select! {
        biased;
        () = drained => Outcome::Interrupted,
        () = lost => Outcome::LeaseLost,
        result = &mut work => Outcome::Finished(result),
    }
}

async fn beat_logged(pool: &PgPool, worker: &str) {
    if let Err(error) = jobs::heartbeat(pool, worker).await {
        tracing::warn!(%error, "heartbeat failed");
    }
}

/// Renews the lease of job `id` and the heartbeat; returns only when the lease is lost: another worker holds it, or it
/// ran out because no renewal got through in time.
async fn keep_lease(pool: &PgPool, config: &WorkerConfig, id: i64, beat: &mut Interval) {
    let mut renew = interval(config.lease / 3);
    renew.set_missed_tick_behavior(MissedTickBehavior::Delay);
    renew.reset();
    let mut held_since = Instant::now();
    loop {
        // The limit also ends a renewal that hangs on a dead connection.
        let left = config.lease.saturating_sub(held_since.elapsed());
        match timeout(left, renewed(pool, config, id, beat, &mut renew)).await {
            Ok(Some(since)) => held_since = since,
            Ok(None) => return,
            Err(_) => {
                tracing::warn!(job = id, "the lease ran out before it could be renewed");
                return;
            }
        }
    }
}

/// Beats until the lease of job `id` is renewed: the moment just before the renewal was asked for, or `None` when
/// this worker no longer holds the lease. A renewal that fails is tried again at the next tick.
async fn renewed(
    pool: &PgPool,
    config: &WorkerConfig,
    id: i64,
    beat: &mut Interval,
    renew: &mut Interval,
) -> Option<Instant> {
    loop {
        tokio::select! {
            _ = beat.tick() => beat_logged(pool, &config.worker_id).await,
            _ = renew.tick() => {
                let asked = Instant::now();
                match jobs::extend(pool, id, &config.worker_id, config.lease).await {
                    Ok(held) => return held.then_some(asked),
                    Err(error) => tracing::warn!(%error, "lease renewal failed"),
                }
            }
        }
    }
}

async fn record_done(pool: &PgPool, worker: &str, job: &Job) -> Result<(), DbError> {
    if !jobs::complete(pool, job.id, worker).await? {
        tracing::warn!(
            job = job.id,
            "finished after the lease was lost; not recorded"
        );
    }
    Ok(())
}

async fn record_failure(
    pool: &PgPool,
    config: &WorkerConfig,
    job: &Job,
    failure: &JobError,
) -> Result<(), DbError> {
    tracing::warn!(job = job.id, kind = %job.kind, error = %failure, "job failed");
    let after = jobs::fail(pool, job, &config.worker_id, failure, &config.backoff).await?;
    if after == Some(AfterFailure::Dead) {
        tracing::error!(job = job.id, kind = %job.kind, "job is dead");
    }
    Ok(())
}

async fn settle(pool: &PgPool, config: &WorkerConfig, job: &Job, outcome: Outcome) {
    let worker = config.worker_id.as_str();
    let recorded = match outcome {
        Outcome::Finished(Ok(())) => record_done(pool, worker, job).await,
        Outcome::Finished(Err(failure)) => record_failure(pool, config, job, &failure).await,
        Outcome::LeaseLost => {
            tracing::warn!(job = job.id, "lease lost; another worker may run the job");
            Ok(())
        }
        Outcome::Interrupted => {
            tracing::info!(job = job.id, "stopping: job released");
            jobs::release(pool, job.id, worker).await.map(|_| ())
        }
    };
    if let Err(error) = recorded {
        // The lease expires by itself and the job is claimed again: nothing is lost.
        tracing::warn!(job = job.id, %error, "could not record the outcome");
    }
}
