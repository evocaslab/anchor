//! A job queue in PostgreSQL (feature `jobs`) for work that must happen but not inside a request.
//!
//! A job is a row of `anchor_jobs`; the consumer creates the tables by copying [`SCHEMA_SQL`] (`sql/jobs.sql`) into
//! its own migrations. [`claim`] takes the next due row with `FOR UPDATE SKIP LOCKED` and leases it: two workers
//! never get the same row, and a worker that dies leaves a lease that expires, after which the row is claimed again.
//! A job therefore runs **at least once** and its effect must be idempotent. A failure is retried after an
//! exponential backoff with full jitter ([`Backoff`]); after `max_attempts` claims the row is `dead` and stays until
//! an operator looks ([`list_dead`], [`retry`]). [`crate::worker::run_worker`] is the loop that does all of it
//! ([HQ jobs-and-integrations](https://github.com/evocaslab/hq/blob/main/practices/jobs-and-integrations.md)).
//!
//! Every time stamp is the database's `now()`, so workers on machines with different clocks agree on a lease.
//! A worker id must be unique per running process: it is what stops a worker that lost its lease from writing a
//! result.

use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

use serde_json::Value;
use sqlx::{PgConnection, PgPool};

use crate::error::DbError;

/// The tables of the queue, to copy into the consumer's migrations.
pub const SCHEMA_SQL: &str = include_str!("../sql/jobs.sql");

/// Claims a failing job usually gets before it is `dead`.
pub const DEFAULT_MAX_ATTEMPTS: i32 = 5;

/// Longest `last_error` kept, in characters (the column's check).
const MAX_ERROR_CHARS: usize = 2000;

/// A claimed job: what a handler needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The row's id.
    pub id: i64,
    /// Which handler runs it.
    pub kind: String,
    /// The parameters given to [`enqueue`].
    pub payload: Value,
    /// Claims so far, this one included (1 on the first run).
    pub attempts: i32,
    /// Claims after which a failure makes the job `dead`.
    pub max_attempts: i32,
}

/// How a handler failed.
#[derive(Debug, thiserror::Error)]
pub enum JobError {
    /// Worth another try after the backoff (a network blip, a busy resource).
    #[error("transient: {0}")]
    Transient(String),
    /// Will never work (a bad payload, a refusal): the job is `dead` at once.
    #[error("permanent: {0}")]
    Permanent(String),
}

/// Where a failure left a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterFailure {
    /// Queued again, due after the backoff.
    Retry,
    /// Given up; [`retry`] brings it back.
    Dead,
}

/// A job that gave up, as [`list_dead`] shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadJob {
    /// The row's id, for [`retry`].
    pub id: i64,
    /// The job's kind.
    pub kind: String,
    /// Claims it had.
    pub attempts: i32,
    /// Claims it was allowed.
    pub max_attempts: i32,
    /// When it gave up, UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub finished_at: Option<String>,
    /// The last failure's message.
    pub last_error: Option<String>,
}

/// The longest delay before the next try after the `attempts`-th failed claim: `base`, doubled for every further
/// attempt, never more than `cap`.
#[must_use]
pub fn backoff_ceiling(attempts: i32, base: Duration, cap: Duration) -> Duration {
    let doublings = u32::try_from(attempts.saturating_sub(1))
        .unwrap_or(0)
        .min(31);
    base.saturating_mul(1_u32 << doublings).min(cap)
}

/// Full jitter: the share `unit` (0 to 1, clamped; not a number counts as 1) of `ceiling`, so that many jobs that
/// failed together do not come back together.
#[must_use]
pub fn full_jitter(ceiling: Duration, unit: f64) -> Duration {
    let unit = if unit.is_nan() {
        1.0
    } else {
        unit.clamp(0.0, 1.0)
    };
    Duration::try_from_secs_f64(ceiling.as_secs_f64() * unit)
        .map_or(ceiling, |delay| delay.min(ceiling))
}

/// A number in `0..1` from the standard library's randomly keyed hasher: enough to spread retries, not for secrets.
#[must_use]
pub fn random_unit() -> f64 {
    let bits = RandomState::new().hash_one(0_u8);
    let high = u32::try_from(bits >> 32).unwrap_or(u32::MAX);
    f64::from(high) / (f64::from(u32::MAX) + 1.0)
}

/// The delay between tries of a failing job.
#[derive(Debug, Clone, Copy)]
pub struct Backoff {
    /// The ceiling after the first failure.
    pub base: Duration,
    /// The largest ceiling.
    pub cap: Duration,
    /// The source of the jitter, a number in `0..=1`: [`random_unit`]; a test passes a fixed one.
    pub draw: fn() -> f64,
}

impl Default for Backoff {
    /// Ceilings of 5 s, 10 s, 20 s ... up to one hour, with random jitter.
    fn default() -> Self {
        Self {
            base: Duration::from_secs(5),
            cap: Duration::from_secs(3600),
            draw: random_unit,
        }
    }
}

impl Backoff {
    /// The delay after the `attempts`-th failed claim: [`full_jitter`] of [`backoff_ceiling`].
    #[must_use]
    pub fn delay(&self, attempts: i32) -> Duration {
        full_jitter(
            backoff_ceiling(attempts, self.base, self.cap),
            (self.draw)(),
        )
    }
}

/// Adds a job that is due now and returns its id.
///
/// # Errors
/// Database errors, a `kind` that is empty or longer than 64 characters, or `max_attempts` below 1.
pub async fn enqueue(
    pool: &PgPool,
    kind: &str,
    payload: &Value,
    max_attempts: i32,
) -> Result<i64, DbError> {
    let mut connection = pool.acquire().await?;
    enqueue_in(&mut connection, kind, payload, max_attempts).await
}

/// [`enqueue`] on an open connection or transaction: the job exists exactly when the caller's own writes commit.
///
/// # Errors
/// As [`enqueue`].
pub async fn enqueue_in(
    connection: &mut PgConnection,
    kind: &str,
    payload: &Value,
    max_attempts: i32,
) -> Result<i64, DbError> {
    let id = sqlx::query_scalar(
        "INSERT INTO anchor_jobs (kind, payload, max_attempts) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(kind)
    .bind(payload)
    .bind(max_attempts)
    .fetch_one(connection)
    .await?;
    Ok(id)
}

/// [`enqueue`] with a dedupe key: while a job of this `kind` with this `key` is queued or running, nothing is added
/// and that job's id is returned; its payload and `max_attempts` stay as they were. A `done` or `dead` job gives the
/// key up.
///
/// A running job may have read its data before this call, so a key fits work for which one unfinished run is enough.
///
/// # Errors
/// As [`enqueue`], or a `key` that is empty or longer than 200 characters.
pub async fn enqueue_unique(
    pool: &PgPool,
    kind: &str,
    payload: &Value,
    max_attempts: i32,
    key: &str,
) -> Result<i64, DbError> {
    let mut connection = pool.acquire().await?;
    enqueue_unique_in(&mut connection, kind, payload, max_attempts, key).await
}

/// [`enqueue_unique`] on an open connection or transaction, as [`enqueue_in`]. The job it returns, new or existing,
/// stays locked until the transaction ends (it is not claimed, renewed or completed meanwhile): commit soon.
///
/// # Errors
/// As [`enqueue_unique`].
pub async fn enqueue_unique_in(
    connection: &mut PgConnection,
    kind: &str,
    payload: &Value,
    max_attempts: i32,
    key: &str,
) -> Result<i64, DbError> {
    // The update changes nothing: unlike DO NOTHING it returns the existing row, also one another enqueue has just
    // committed. The predicate is that of the index `anchor_jobs_dedupe`.
    let id = sqlx::query_scalar(
        "INSERT INTO anchor_jobs (kind, payload, max_attempts, dedupe_key) VALUES ($1, $2, $3, $4)
         ON CONFLICT (kind, dedupe_key) WHERE state IN ('queued', 'running')
         DO UPDATE SET dedupe_key = EXCLUDED.dedupe_key
         RETURNING id",
    )
    .bind(kind)
    .bind(payload)
    .bind(max_attempts)
    .bind(key)
    .fetch_one(connection)
    .await?;
    Ok(id)
}

/// Claims the next due job of one of `kinds` for `worker` and leases it for `lease`; `None` when nothing is due.
///
/// Due means queued with its time passed, or running with an expired lease (its worker died). A job whose lease
/// expired on its last attempt is made `dead` instead. Jobs of other kinds stay queued, so an old worker in a
/// rolling deploy does not touch a new kind.
///
/// # Errors
/// Database errors.
pub async fn claim(
    pool: &PgPool,
    worker: &str,
    lease: Duration,
    kinds: &[&str],
) -> Result<Option<Job>, DbError> {
    sqlx::query(
        "UPDATE anchor_jobs
         SET state = 'dead', leased_until = NULL, leased_by = NULL,
             last_error = 'lease expired on the last attempt', updated_at = now(), finished_at = now()
         WHERE state = 'running' AND leased_until < now() AND attempts >= max_attempts",
    )
    .execute(pool)
    .await?;
    let row: Option<(i64, String, Value, i32, i32)> = sqlx::query_as(
        "WITH next AS (
             SELECT id FROM anchor_jobs
             WHERE kind = ANY($3)
               AND ((state = 'queued' AND run_after <= now())
                    OR (state = 'running' AND leased_until < now() AND attempts < max_attempts))
             ORDER BY run_after, id
             LIMIT 1
             FOR UPDATE SKIP LOCKED
         )
         UPDATE anchor_jobs j
         SET state = 'running', attempts = j.attempts + 1, leased_by = $1,
             leased_until = now() + make_interval(secs => $2), updated_at = now()
         FROM next
         WHERE j.id = next.id
         RETURNING j.id, j.kind, j.payload, j.attempts, j.max_attempts",
    )
    .bind(worker)
    .bind(lease.as_secs_f64())
    .bind(kinds)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, kind, payload, attempts, max_attempts)| Job {
        id,
        kind,
        payload,
        attempts,
        max_attempts,
    }))
}

/// Pushes the lease of a running job forward; `false` when `worker` no longer holds it.
///
/// # Errors
/// Database errors.
pub async fn extend(
    pool: &PgPool,
    id: i64,
    worker: &str,
    lease: Duration,
) -> Result<bool, DbError> {
    let done = sqlx::query(
        "UPDATE anchor_jobs SET leased_until = now() + make_interval(secs => $3), updated_at = now()
         WHERE id = $1 AND leased_by = $2 AND state = 'running'",
    )
    .bind(id)
    .bind(worker)
    .bind(lease.as_secs_f64())
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Marks a job done; `false` when `worker` no longer holds the lease (nothing is then recorded).
///
/// # Errors
/// Database errors.
pub async fn complete(pool: &PgPool, id: i64, worker: &str) -> Result<bool, DbError> {
    let done = sqlx::query(
        "UPDATE anchor_jobs
         SET state = 'done', leased_until = NULL, leased_by = NULL, last_error = NULL,
             updated_at = now(), finished_at = now()
         WHERE id = $1 AND leased_by = $2 AND state = 'running'",
    )
    .bind(id)
    .bind(worker)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Records a failure: queued again after `backoff`, or `dead` when it was permanent or the attempts are used up.
/// `None` when `worker` no longer holds the lease. The message is cut to 2000 characters; it is stored, so a handler
/// keeps secrets and personal data out of it.
///
/// # Errors
/// Database errors.
pub async fn fail(
    pool: &PgPool,
    job: &Job,
    worker: &str,
    error: &JobError,
    backoff: &Backoff,
) -> Result<Option<AfterFailure>, DbError> {
    let (message, permanent) = match error {
        JobError::Transient(message) => (message, false),
        JobError::Permanent(message) => (message, true),
    };
    // PostgreSQL text cannot hold NUL: such a message must not stop the failure from being recorded.
    let message: String = message
        .chars()
        .filter(|c| *c != '\0')
        .take(MAX_ERROR_CHARS)
        .collect();
    let state: Option<String> = sqlx::query_scalar(
        "UPDATE anchor_jobs
         SET state = CASE WHEN $4 OR attempts >= max_attempts THEN 'dead' ELSE 'queued' END,
             run_after = now() + make_interval(secs => $3), leased_until = NULL, leased_by = NULL,
             last_error = $5, updated_at = now(),
             finished_at = CASE WHEN $4 OR attempts >= max_attempts THEN now() END
         WHERE id = $1 AND leased_by = $2 AND state = 'running'
         RETURNING state",
    )
    .bind(job.id)
    .bind(worker)
    .bind(backoff.delay(job.attempts).as_secs_f64())
    .bind(permanent)
    .bind(message)
    .fetch_optional(pool)
    .await?;
    Ok(state.map(|state| {
        if state == "dead" {
            AfterFailure::Dead
        } else {
            AfterFailure::Retry
        }
    }))
}

/// Gives a running job back at once (a graceful stop): due now, and this claim does not count as an attempt.
///
/// # Errors
/// Database errors.
pub async fn release(pool: &PgPool, id: i64, worker: &str) -> Result<bool, DbError> {
    let done = sqlx::query(
        "UPDATE anchor_jobs
         SET state = 'queued', attempts = attempts - 1, run_after = now(), leased_until = NULL, leased_by = NULL,
             updated_at = now()
         WHERE id = $1 AND leased_by = $2 AND state = 'running'",
    )
    .bind(id)
    .bind(worker)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Records that `worker` is alive (its row appears on the first call).
///
/// # Errors
/// Database errors.
pub async fn heartbeat(pool: &PgPool, worker: &str) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO anchor_worker_heartbeats (worker_id) VALUES ($1)
         ON CONFLICT (worker_id) DO UPDATE SET beat_at = now()",
    )
    .bind(worker)
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes the heartbeat row of a worker that stops.
///
/// # Errors
/// Database errors.
pub async fn forget_worker(pool: &PgPool, worker: &str) -> Result<(), DbError> {
    sqlx::query("DELETE FROM anchor_worker_heartbeats WHERE worker_id = $1")
        .bind(worker)
        .execute(pool)
        .await?;
    Ok(())
}

/// Whether some worker beat within `max_age`: for a health check of the worker process.
///
/// # Errors
/// Database errors.
pub async fn worker_alive(pool: &PgPool, max_age: Duration) -> Result<bool, DbError> {
    let alive = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM anchor_worker_heartbeats
                        WHERE beat_at > now() - make_interval(secs => $1))",
    )
    .bind(max_age.as_secs_f64())
    .fetch_one(pool)
    .await?;
    Ok(alive)
}

/// Deletes `done` jobs finished, and worker heartbeats last seen, more than `days` days ago; returns how many jobs
/// went. `dead`, `queued` and `running` jobs are never touched. For an operator command run by a role that may
/// delete.
///
/// # Errors
/// Database errors (a role without DELETE).
pub async fn prune(pool: &PgPool, days: u32) -> Result<u64, DbError> {
    let days = i32::try_from(days).unwrap_or(i32::MAX);
    let jobs = sqlx::query(
        "DELETE FROM anchor_jobs WHERE state = 'done' AND finished_at < now() - make_interval(days => $1)",
    )
    .bind(days)
    .execute(pool)
    .await?;
    sqlx::query(
        "DELETE FROM anchor_worker_heartbeats WHERE beat_at < now() - make_interval(days => $1)",
    )
    .bind(days)
    .execute(pool)
    .await?;
    Ok(jobs.rows_affected())
}

/// The dead jobs, oldest first, at most `limit`.
///
/// # Errors
/// Database errors.
pub async fn list_dead(pool: &PgPool, limit: u32) -> Result<Vec<DeadJob>, DbError> {
    type Row = (i64, String, i32, i32, Option<String>, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, attempts, max_attempts,
                to_char(finished_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),
                last_error
         FROM anchor_jobs WHERE state = 'dead' ORDER BY finished_at, id LIMIT $1",
    )
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, kind, attempts, max_attempts, finished_at, last_error)| DeadJob {
                id,
                kind,
                attempts,
                max_attempts,
                finished_at,
                last_error,
            },
        )
        .collect())
}

/// Puts a dead job back in the queue: due now, with the full number of attempts again. The last error stays until
/// the next outcome. `false` when no dead job has this id, or a queued or running job has taken its dedupe key.
///
/// # Errors
/// Database errors, among them a unique violation when the key is taken at the very same moment.
pub async fn retry(pool: &PgPool, id: i64) -> Result<bool, DbError> {
    let done = sqlx::query(
        "UPDATE anchor_jobs j
         SET state = 'queued', attempts = 0, run_after = now(), finished_at = NULL, updated_at = now()
         WHERE j.id = $1 AND j.state = 'dead'
           AND NOT EXISTS (SELECT 1 FROM anchor_jobs o
                           WHERE o.kind = j.kind AND o.dedupe_key = j.dedupe_key
                             AND o.state IN ('queued', 'running'))",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}
