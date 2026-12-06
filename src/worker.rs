//! The worker loop of the job queue (feature `jobs`): claim, run the [`Handler`] of the job's kind, keep the lease
//! and the heartbeat alive while it runs, record the outcome, and on a stop signal finish or release the running job.

use std::future::Future;
use std::pin::{Pin, pin};
use std::time::Duration;

use sqlx::PgPool;
use tokio::time::{Interval, MissedTickBehavior, interval, sleep};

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
/// lost or the grace period of a stop runs out, and it must not block its thread, or the lease is not renewed. A panic
/// is not caught: it ends [`run_worker`], and the job comes back when its lease expires.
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
/// [`DbError::Config`] for no handlers or unusable timings, and a database error when the first heartbeat fails.
/// Later database errors are logged and retried: an outcome that cannot be recorded comes back with the lease.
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
        let job = jobs::claim(pool, worker, config.lease, &kinds)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "claim failed");
                None
            });
        let Some(job) = job else {
            tokio::select! {
                () = &mut stop => stopping = true,
                _ = beat.tick() => beat_logged(pool, worker).await,
                () = sleep(config.poll) => {}
            }
            continue;
        };
        tracing::info!(job = job.id, kind = %job.kind, attempt = job.attempts, "job claimed");
        let outcome = {
            let handler = handlers.iter().find(|handler| handler.kind() == job.kind);
            let mut work: HandlerFuture<'_> = match handler {
                Some(handler) => handler.run(pool, &job),
                // `claim` asks only for the handlers' kinds.
                None => Box::pin(std::future::ready(Err(JobError::Permanent(
                    "no handler for this kind".to_owned(),
                )))),
            };
            let drained = pin!(async {
                stop.as_mut().await;
                stopping = true;
                sleep(config.grace).await;
            });
            // Polled beside the handler, not between its polls: a slow renewal never pauses the work.
            let lost = pin!(keep_lease(pool, config, job.id, &mut beat));
            tokio::select! {
                biased;
                () = drained => Outcome::Interrupted,
                () = lost => Outcome::LeaseLost,
                result = &mut work => Outcome::Finished(result),
            }
        };
        settle(pool, config, &job, outcome).await;
    }
    if let Err(error) = jobs::forget_worker(pool, worker).await {
        tracing::warn!(%error, "heartbeat row not removed");
    }
    tracing::info!(worker, "worker stopped");
    Ok(())
}

async fn beat_logged(pool: &PgPool, worker: &str) {
    if let Err(error) = jobs::heartbeat(pool, worker).await {
        tracing::warn!(%error, "heartbeat failed");
    }
}

/// Renews the lease of job `id` and the heartbeat; returns only when the lease is lost.
async fn keep_lease(pool: &PgPool, config: &WorkerConfig, id: i64, beat: &mut Interval) {
    let mut renew = interval(config.lease / 3);
    renew.set_missed_tick_behavior(MissedTickBehavior::Delay);
    renew.reset();
    loop {
        tokio::select! {
            _ = beat.tick() => beat_logged(pool, &config.worker_id).await,
            _ = renew.tick() => match jobs::extend(pool, id, &config.worker_id, config.lease).await {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => tracing::warn!(%error, "lease renewal failed"),
            },
        }
    }
}

async fn settle(pool: &PgPool, config: &WorkerConfig, job: &Job, outcome: Outcome) {
    let worker = config.worker_id.as_str();
    let recorded = match outcome {
        Outcome::Finished(Ok(())) => jobs::complete(pool, job.id, worker).await.map(|held| {
            if !held {
                tracing::warn!(
                    job = job.id,
                    "finished after the lease was lost; not recorded"
                );
            }
        }),
        Outcome::Finished(Err(failure)) => {
            tracing::warn!(job = job.id, kind = %job.kind, error = %failure, "job failed");
            jobs::fail(pool, job, worker, &failure, &config.backoff)
                .await
                .map(|after| {
                    if after == Some(AfterFailure::Dead) {
                        tracing::error!(job = job.id, kind = %job.kind, "job is dead");
                    }
                })
        }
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
