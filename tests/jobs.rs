//! The job queue (feature `jobs`) against a real PostgreSQL; skips like `tests/database.rs` without
//! `ANCHOR_TEST_DATABASE_URL`. A lease is moved into the past by SQL instead of waiting for it.

#![cfg(feature = "jobs")]

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anchor::DbError;
use anchor::jobs::{self, AfterFailure, Backoff, Job, JobError};
use anchor::testing::{TestDb, admin_url_from_env};
use anchor::worker::{Handler, HandlerFuture, WorkerConfig, run_worker};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::{Notify, oneshot};

const ENV: &str = "ANCHOR_TEST_DATABASE_URL";
const LEASE: Duration = Duration::from_secs(60);
const KINDS: &[&str] = &["noop"];

/// A database with the queue's tables, or `None` after saying why the test does nothing.
async fn queue() -> Option<TestDb> {
    let Ok(url) = admin_url_from_env(ENV) else {
        assert!(std::env::var_os("CI").is_none(), "{ENV} must be set in CI");
        eprintln!("SKIPPED: {ENV} is not set, the database tests did nothing");
        return None;
    };
    let db = TestDb::empty(&url)
        .await
        .unwrap_or_else(|e| panic!("create test database: {e}"));
    sqlx::raw_sql(jobs::SCHEMA_SQL)
        .execute(&db.pool)
        .await
        .unwrap_or_else(|e| panic!("apply jobs schema: {e}"));
    Some(db)
}

/// No delay between tries.
fn at_once() -> Backoff {
    Backoff {
        draw: || 0.0,
        ..Backoff::default()
    }
}

async fn add(pool: &PgPool, max_attempts: i32) -> i64 {
    jobs::enqueue(pool, "noop", &json!({}), max_attempts)
        .await
        .unwrap_or_else(|e| panic!("enqueue job: {e}"))
}

async fn claim(pool: &PgPool, worker: &str) -> Option<Job> {
    jobs::claim(pool, worker, LEASE, KINDS)
        .await
        .unwrap_or_else(|e| panic!("claim job: {e}"))
}

async fn state_of(pool: &PgPool, id: i64) -> (String, i32) {
    sqlx::query_as("SELECT state, attempts FROM anchor_jobs WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap_or_else(|e| panic!("read job {id}: {e}"))
}

async fn expire_lease(pool: &PgPool, id: i64) {
    sqlx::query("UPDATE anchor_jobs SET leased_until = now() - interval '1 second' WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap_or_else(|e| panic!("expire lease for {id}: {e}"));
}

async fn wait_for_state(pool: &PgPool, id: i64, wanted: &str) {
    let started = Instant::now();
    while state_of(pool, id).await.0 != wanted {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "job {id} never became {wanted}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_workers_never_run_one_job() {
    let Some(db) = queue().await else { return };
    let mut queued = HashSet::new();
    for _ in 0..40 {
        queued.insert(add(&db.pool, 5).await);
    }
    let tasks: Vec<_> = (0..4)
        .map(|n| {
            let pool = db.pool.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                while let Some(job) = claim(&pool, &format!("w{n}")).await {
                    got.push(job.id);
                }
                got
            })
        })
        .collect();
    let mut seen = HashSet::new();
    for task in tasks {
        for id in task.await.unwrap() {
            assert!(seen.insert(id), "job {id} was claimed twice");
        }
    }
    assert_eq!(seen, queued);
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn an_expired_lease_hands_the_job_over() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 5).await;
    let first = claim(&db.pool, "w1").await.unwrap();
    assert_eq!((first.id, first.attempts), (id, 1));
    assert!(claim(&db.pool, "w2").await.is_none(), "the lease holds");

    expire_lease(&db.pool, id).await;
    let second = claim(&db.pool, "w2").await.unwrap();
    assert_eq!((second.id, second.attempts), (id, 2));

    // The revived first worker can neither renew, complete, fail nor release.
    assert!(!jobs::extend(&db.pool, id, "w1", LEASE).await.unwrap());
    assert!(!jobs::complete(&db.pool, id, "w1").await.unwrap());
    let late = JobError::Transient("late".into());
    assert_eq!(
        jobs::fail(&db.pool, &first, "w1", &late, &at_once())
            .await
            .unwrap(),
        None
    );
    assert!(!jobs::release(&db.pool, id, "w1").await.unwrap());

    assert!(jobs::extend(&db.pool, id, "w2", LEASE).await.unwrap());
    assert!(jobs::complete(&db.pool, id, "w2").await.unwrap());
    assert_eq!(state_of(&db.pool, id).await.0, "done");
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn the_last_failure_makes_the_job_dead_and_retry_brings_it_back() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 3).await;
    let boom = JobError::Transient("boom\0".into());
    for attempt in 1..=3 {
        let job = claim(&db.pool, "w1").await.unwrap();
        assert_eq!(job.attempts, attempt);
        let after = jobs::fail(&db.pool, &job, "w1", &boom, &at_once())
            .await
            .unwrap();
        let expected = if attempt < 3 {
            AfterFailure::Retry
        } else {
            AfterFailure::Dead
        };
        assert_eq!(after, Some(expected));
    }
    assert!(claim(&db.pool, "w1").await.is_none());

    let dead = jobs::list_dead(&db.pool, 10).await.unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!((dead[0].id, dead[0].attempts), (id, 3));
    assert_eq!(dead[0].last_error.as_deref(), Some("boom"));
    assert!(dead[0].finished_at.as_deref().unwrap().ends_with('Z'));

    assert!(jobs::retry(&db.pool, id).await.unwrap());
    assert!(!jobs::retry(&db.pool, id).await.unwrap(), "no longer dead");
    assert_eq!(jobs::list_dead(&db.pool, 10).await.unwrap(), []);
    assert_eq!(claim(&db.pool, "w1").await.unwrap().attempts, 1);
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_failure_waits_for_its_backoff_and_a_permanent_one_gives_up_at_once() {
    let Some(db) = queue().await else { return };
    let later = add(&db.pool, 5).await;
    let job = claim(&db.pool, "w1").await.unwrap();
    let slow = Backoff {
        draw: || 1.0,
        ..Backoff::default()
    };
    let blip = JobError::Transient("blip".into());
    jobs::fail(&db.pool, &job, "w1", &blip, &slow)
        .await
        .unwrap();
    assert_eq!(state_of(&db.pool, later).await, ("queued".to_owned(), 1));
    assert!(claim(&db.pool, "w1").await.is_none(), "not due for 5 s");

    let broken = add(&db.pool, 5).await;
    let job = claim(&db.pool, "w1").await.unwrap();
    let never = JobError::Permanent("bad payload".into());
    let after = jobs::fail(&db.pool, &job, "w1", &never, &at_once())
        .await
        .unwrap();
    assert_eq!(after, Some(AfterFailure::Dead));
    assert_eq!(state_of(&db.pool, broken).await, ("dead".to_owned(), 1));
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn expiry_on_the_last_attempt_makes_the_job_dead() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 1).await;
    claim(&db.pool, "w1").await.unwrap();
    expire_lease(&db.pool, id).await;
    assert!(claim(&db.pool, "w2").await.is_none());
    assert_eq!(state_of(&db.pool, id).await.0, "dead");
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn release_does_not_count_and_other_kinds_are_left_alone() {
    let Some(db) = queue().await else { return };
    let other = jobs::enqueue(&db.pool, "other", &json!({}), 5)
        .await
        .unwrap();
    assert!(claim(&db.pool, "w1").await.is_none());
    assert_eq!(state_of(&db.pool, other).await, ("queued".to_owned(), 0));

    let id = add(&db.pool, 5).await;
    claim(&db.pool, "w1").await.unwrap();
    assert!(jobs::release(&db.pool, id, "w1").await.unwrap());
    assert_eq!(state_of(&db.pool, id).await, ("queued".to_owned(), 0));
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_job_enqueued_in_a_transaction_exists_only_after_commit() {
    let Some(db) = queue().await else { return };
    let mut tx = anchor::begin(&db.pool).await.unwrap();
    jobs::enqueue_in(&mut tx, "noop", &json!({ "n": 1 }), 5)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(claim(&db.pool, "w1").await.is_none());

    let mut tx = anchor::begin(&db.pool).await.unwrap();
    jobs::enqueue_in(&mut tx, "noop", &json!({ "n": 2 }), 5)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        claim(&db.pool, "w1").await.unwrap().payload,
        json!({ "n": 2 })
    );
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn prune_removes_old_done_jobs_only_and_heartbeats_tell_who_is_alive() {
    let Some(db) = queue().await else { return };
    let done = add(&db.pool, 5).await;
    claim(&db.pool, "w1").await.unwrap();
    jobs::complete(&db.pool, done, "w1").await.unwrap();
    let waiting = add(&db.pool, 5).await;
    assert_eq!(jobs::prune(&db.pool, 7).await.unwrap(), 0, "too young");
    sqlx::query("UPDATE anchor_jobs SET finished_at = now() - interval '8 days'")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(jobs::prune(&db.pool, 7).await.unwrap(), 1);
    assert_eq!(state_of(&db.pool, waiting).await.0, "queued");

    let age = Duration::from_secs(30);
    assert!(!jobs::worker_alive(&db.pool, age).await.unwrap());
    jobs::heartbeat(&db.pool, "w1").await.unwrap();
    jobs::heartbeat(&db.pool, "w1").await.unwrap();
    assert!(jobs::worker_alive(&db.pool, age).await.unwrap());
    jobs::forget_worker(&db.pool, "w1").await.unwrap();
    assert!(!jobs::worker_alive(&db.pool, age).await.unwrap());
    db.cleanup().await.unwrap();
}

async fn add_keyed(pool: &PgPool, kind: &str, key: &str) -> i64 {
    jobs::enqueue_unique(pool, kind, &json!({}), 5, key)
        .await
        .unwrap_or_else(|e| panic!("enqueue unique job: {e}"))
}

async fn count_jobs(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM anchor_jobs")
        .fetch_one(pool)
        .await
        .unwrap_or_else(|e| panic!("count jobs: {e}"))
}

#[tokio::test]
async fn the_same_key_twice_gives_one_job_until_it_finishes() {
    let Some(db) = queue().await else { return };
    let id = add_keyed(&db.pool, "noop", "report-7").await;
    assert_eq!(add_keyed(&db.pool, "noop", "report-7").await, id, "queued");
    claim(&db.pool, "w1").await.unwrap();
    assert_eq!(add_keyed(&db.pool, "noop", "report-7").await, id, "running");
    assert_eq!(state_of(&db.pool, id).await, ("running".to_owned(), 1));
    assert_eq!(count_jobs(&db.pool).await, 1);

    assert!(jobs::complete(&db.pool, id, "w1").await.unwrap());
    let next = add_keyed(&db.pool, "noop", "report-7").await;
    assert_ne!(next, id, "the first one finished");
    assert_eq!(count_jobs(&db.pool).await, 2);
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_key_belongs_to_its_kind_and_a_job_without_one_is_never_merged() {
    let Some(db) = queue().await else { return };
    let noop = add_keyed(&db.pool, "noop", "k").await;
    assert_ne!(add_keyed(&db.pool, "other", "k").await, noop);
    assert_ne!(add_keyed(&db.pool, "noop", "l").await, noop);
    assert_ne!(add(&db.pool, 5).await, add(&db.pool, 5).await);
    assert_eq!(count_jobs(&db.pool).await, 5);
    assert!(
        jobs::enqueue_unique(&db.pool, "noop", &json!({}), 5, "")
            .await
            .is_err(),
        "an empty key"
    );
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn enqueue_rejects_invalid_kind_and_max_attempts() {
    let Some(db) = queue().await else { return };
    let long = "a".repeat(65);
    for (kind, max_attempts) in [("", 5), (long.as_str(), 5), ("noop", 0)] {
        let added = jobs::enqueue(&db.pool, kind, &json!({}), max_attempts).await;
        assert!(
            matches!(added, Err(DbError::Sqlx(_))),
            "kind {kind:?}, max_attempts {max_attempts}: {added:?}"
        );
    }
    assert_eq!(count_jobs(&db.pool).await, 0);
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_dead_job_frees_its_key_and_is_not_retried_beside_its_successor() {
    let Some(db) = queue().await else { return };
    let first = add_keyed(&db.pool, "noop", "k").await;
    let job = claim(&db.pool, "w1").await.unwrap();
    let never = JobError::Permanent("bad".into());
    jobs::fail(&db.pool, &job, "w1", &never, &at_once())
        .await
        .unwrap();

    let second = add_keyed(&db.pool, "noop", "k").await;
    assert_ne!(second, first);
    assert!(
        !jobs::retry(&db.pool, first).await.unwrap(),
        "the key is taken"
    );
    assert_eq!(state_of(&db.pool, first).await.0, "dead");

    claim(&db.pool, "w1").await.unwrap();
    assert!(jobs::complete(&db.pool, second, "w1").await.unwrap());
    assert!(jobs::retry(&db.pool, first).await.unwrap());
    assert_eq!(add_keyed(&db.pool, "noop", "k").await, first);
    db.cleanup().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_enqueues_of_one_key_agree_on_one_job() {
    let Some(db) = queue().await else { return };
    let tasks: Vec<_> = (0..16)
        .map(|_| {
            let pool = db.pool.clone();
            tokio::spawn(async move { add_keyed(&pool, "noop", "k").await })
        })
        .collect();
    let mut ids = HashSet::new();
    for task in tasks {
        ids.insert(task.await.unwrap());
    }
    assert_eq!(ids.len(), 1);
    assert_eq!(count_jobs(&db.pool).await, 1);
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_keyed_enqueue_follows_its_transaction() {
    let Some(db) = queue().await else { return };
    let mut tx = anchor::begin(&db.pool).await.unwrap();
    jobs::enqueue_unique_in(&mut tx, "noop", &json!({}), 5, "k")
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(count_jobs(&db.pool).await, 0);

    let mut tx = anchor::begin(&db.pool).await.unwrap();
    let id = jobs::enqueue_unique_in(&mut tx, "noop", &json!({}), 5, "k")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(add_keyed(&db.pool, "noop", "k").await, id);
    db.cleanup().await.unwrap();
}

/// Counts its runs and takes `work` for each.
struct Slow {
    work: Duration,
    runs: Arc<AtomicU32>,
}

impl Handler for Slow {
    fn kind(&self) -> &'static str {
        "noop"
    }

    fn run<'a>(&'a self, _pool: &'a PgPool, _job: &'a Job) -> HandlerFuture<'a> {
        Box::pin(async move {
            self.runs.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.work).await;
            Ok(())
        })
    }
}

type Running = tokio::task::JoinHandle<Result<(), DbError>>;

fn start(pool: &PgPool, config: WorkerConfig, work: Duration) -> (oneshot::Sender<()>, Running) {
    let (stop, stopped) = oneshot::channel::<()>();
    let pool = pool.clone();
    // Spawned: the worker's future must be `Send`.
    let task = tokio::spawn(async move {
        let handlers: Vec<Box<dyn Handler>> = vec![Box::new(Slow {
            work,
            runs: Arc::default(),
        })];
        run_worker(&pool, &handlers, &config, async {
            let _ = stopped.await;
        })
        .await
    });
    (stop, task)
}

fn quick(worker: &str) -> WorkerConfig {
    WorkerConfig {
        poll: Duration::from_millis(20),
        beat: Duration::from_millis(50),
        ..WorkerConfig::new(worker)
    }
}

#[tokio::test]
async fn the_worker_renews_the_lease_of_a_long_job_and_completes_it() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 5).await;
    let config = WorkerConfig {
        lease: Duration::from_millis(600),
        ..quick("w1")
    };
    let (stop, task) = start(&db.pool, config, Duration::from_millis(1500));
    wait_for_state(&db.pool, id, "running").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(claim(&db.pool, "w2").await.is_none(), "renewed past 600 ms");
    wait_for_state(&db.pool, id, "done").await;
    assert_eq!(state_of(&db.pool, id).await.1, 1);
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    assert!(
        !jobs::worker_alive(&db.pool, Duration::from_secs(30))
            .await
            .unwrap(),
        "a stopped worker removes its heartbeat"
    );
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_stop_releases_a_job_that_outlasts_the_grace_period() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 5).await;
    let config = WorkerConfig {
        grace: Duration::from_millis(100),
        ..quick("w1")
    };
    let (stop, task) = start(&db.pool, config, Duration::from_secs(60));
    wait_for_state(&db.pool, id, "running").await;
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(state_of(&db.pool, id).await, ("queued".to_owned(), 0));
    db.cleanup().await.unwrap();
}

/// Fails every run.
struct Failing;

impl Handler for Failing {
    fn kind(&self) -> &'static str {
        "noop"
    }

    fn run<'a>(&'a self, _pool: &'a PgPool, _job: &'a Job) -> HandlerFuture<'a> {
        Box::pin(async { Err(JobError::Transient("boom".into())) })
    }
}

fn start_failing(pool: &PgPool, config: WorkerConfig) -> (oneshot::Sender<()>, Running) {
    let (stop, stopped) = oneshot::channel::<()>();
    let pool = pool.clone();
    let task = tokio::spawn(async move {
        let handlers: Vec<Box<dyn Handler>> = vec![Box::new(Failing)];
        run_worker(&pool, &handlers, &config, async {
            let _ = stopped.await;
        })
        .await
    });
    (stop, task)
}

#[tokio::test]
async fn the_worker_queues_a_failed_job_again_while_it_has_attempts_left() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 5).await;
    let config = WorkerConfig {
        backoff: Backoff {
            draw: || 1.0,
            ..Backoff::default()
        },
        ..quick("w1")
    };
    let (stop, task) = start_failing(&db.pool, config);
    let started = Instant::now();
    while state_of(&db.pool, id).await != ("queued".to_owned(), 1) {
        assert!(started.elapsed() < Duration::from_secs(10), "never retried");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn the_worker_records_the_failure_of_its_handler() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 1).await;
    let (stop, task) = start_failing(&db.pool, quick("w1"));
    wait_for_state(&db.pool, id, "dead").await;
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    let dead = jobs::list_dead(&db.pool, 10).await.unwrap();
    assert_eq!(dead[0].last_error.as_deref(), Some("boom"));
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_worker_that_lost_its_lease_drops_the_job_and_leaves_it_alone() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 5).await;
    let config = WorkerConfig {
        lease: Duration::from_millis(600),
        ..quick("w1")
    };
    let (stop, task) = start(&db.pool, config, Duration::from_secs(60));
    wait_for_state(&db.pool, id, "running").await;
    // w1 may renew between the two statements, so take it over until it works.
    let started = Instant::now();
    loop {
        expire_lease(&db.pool, id).await;
        if claim(&db.pool, "w2").await.is_some() {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no takeover");
    }
    // Longer than the renewal period: w1 has seen the loss.
    tokio::time::sleep(Duration::from_millis(600)).await;
    stop.send(()).unwrap();
    // A worker still on the job would sit out its 8 s grace period.
    tokio::time::timeout(Duration::from_secs(4), task)
        .await
        .expect("the worker is still on the lost job")
        .unwrap()
        .unwrap();
    assert_eq!(state_of(&db.pool, id).await, ("running".to_owned(), 2));
    assert!(jobs::complete(&db.pool, id, "w2").await.unwrap());
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_worker_cut_off_from_the_database_drops_the_job_when_its_lease_runs_out() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 5).await;
    let own = anchor::PoolConfig::new(2, Duration::from_secs(1));
    let cut_off = anchor::connect(&db.url, &own).await.unwrap();
    let config = WorkerConfig {
        lease: Duration::from_millis(600),
        ..quick("w1")
    };
    let (stop, task) = start(&cut_off, config, Duration::from_secs(60));
    wait_for_state(&db.pool, id, "running").await;
    // Every renewal of w1 fails from here on.
    cut_off.close().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let taken = claim(&db.pool, "w2").await;
    assert_eq!(taken.map(|job| job.id), Some(id), "the lease ran out");
    stop.send(()).unwrap();
    // A worker still on the job would sit out its 8 s grace period, beside w2 on the same job.
    tokio::time::timeout(Duration::from_secs(4), task)
        .await
        .expect("the worker is still on the job another worker holds")
        .unwrap()
        .unwrap();
    db.cleanup().await.unwrap();
}

/// Closes the worker's pool, then succeeds or fails, so that the outcome cannot be recorded.
struct CutsOff {
    fail: bool,
}

impl Handler for CutsOff {
    fn kind(&self) -> &'static str {
        "noop"
    }

    fn run<'a>(&'a self, pool: &'a PgPool, _job: &'a Job) -> HandlerFuture<'a> {
        Box::pin(async move {
            pool.close().await;
            if self.fail {
                Err(JobError::Transient("boom".into()))
            } else {
                Ok(())
            }
        })
    }
}

#[tokio::test]
async fn a_worker_survives_when_recording_a_job_outcome_fails() {
    for fail in [false, true] {
        let Some(db) = queue().await else { return };
        let id = add(&db.pool, 5).await;
        let own = anchor::PoolConfig::new(2, Duration::from_secs(1));
        let cut_off = anchor::connect(&db.url, &own).await.unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let pool = cut_off.clone();
        let task = tokio::spawn(async move {
            let handlers: Vec<Box<dyn Handler>> = vec![Box::new(CutsOff { fail })];
            run_worker(&pool, &handlers, &quick("w1"), async {
                let _ = stopped.await;
            })
            .await
        });
        let started = Instant::now();
        while !cut_off.is_closed() {
            assert!(started.elapsed() < Duration::from_secs(10), "never ran");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        stop.send(()).unwrap();
        task.await.unwrap().unwrap();
        assert_eq!(state_of(&db.pool, id).await, ("running".to_owned(), 1));
        expire_lease(&db.pool, id).await;
        assert_eq!(claim(&db.pool, "w2").await.map(|job| job.id), Some(id));
        db.cleanup().await.unwrap();
    }
}

/// Succeeds once its gate opens.
struct Gated {
    gate: Arc<Notify>,
}

impl Handler for Gated {
    fn kind(&self) -> &'static str {
        "noop"
    }

    fn run<'a>(&'a self, _pool: &'a PgPool, _job: &'a Job) -> HandlerFuture<'a> {
        Box::pin(async move {
            self.gate.notified().await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn a_worker_finishing_after_a_takeover_leaves_the_job_to_its_new_owner() {
    let Some(db) = queue().await else { return };
    let id = add(&db.pool, 5).await;
    let gate = Arc::new(Notify::new());
    // The first renewal is 20 s away, so the handler finishes before the worker sees the loss.
    let config = WorkerConfig {
        lease: LEASE,
        ..quick("w1")
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let pool = db.pool.clone();
    let opens = Arc::clone(&gate);
    let task = tokio::spawn(async move {
        let handlers: Vec<Box<dyn Handler>> = vec![Box::new(Gated { gate: opens })];
        run_worker(&pool, &handlers, &config, async {
            let _ = stopped.await;
        })
        .await
    });
    wait_for_state(&db.pool, id, "running").await;
    expire_lease(&db.pool, id).await;
    assert!(claim(&db.pool, "w2").await.is_some(), "no takeover");
    gate.notify_one();
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(state_of(&db.pool, id).await, ("running".to_owned(), 2));
    assert!(jobs::complete(&db.pool, id, "w2").await.unwrap());
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn two_handlers_of_one_kind_are_refused() {
    let pool = anchor::connect_lazy(
        "postgres://u:p@127.0.0.1:1/none",
        &anchor::PoolConfig::new(1, Duration::from_secs(1)),
    )
    .unwrap();
    let handlers: Vec<Box<dyn Handler>> = vec![Box::new(Failing), Box::new(Failing)];
    let refused = run_worker(&pool, &handlers, &quick("w1"), async {}).await;
    assert!(
        matches!(&refused, Err(DbError::Config(why)) if why.contains("noop")),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_stop_ends_an_idle_worker_without_waiting_for_the_next_poll() {
    let Some(db) = queue().await else { return };
    let config = WorkerConfig {
        poll: Duration::from_secs(60),
        ..quick("w1")
    };
    let (stop, task) = start(&db.pool, config, Duration::ZERO);
    let age = Duration::from_secs(30);
    let started = Instant::now();
    while !jobs::worker_alive(&db.pool, age).await.unwrap() {
        assert!(started.elapsed() < Duration::from_secs(10), "never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("the idle worker ignored the stop")
        .unwrap()
        .unwrap();
    assert!(!jobs::worker_alive(&db.pool, age).await.unwrap());
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_worker_without_handlers_or_with_a_zero_period_is_refused() {
    let pool = anchor::connect_lazy(
        "postgres://u:p@127.0.0.1:1/none",
        &anchor::PoolConfig::new(1, Duration::from_secs(1)),
    )
    .unwrap();
    let none: Vec<Box<dyn Handler>> = Vec::new();
    let refused = run_worker(&pool, &none, &quick("w1"), async {}).await;
    assert!(matches!(refused, Err(DbError::Config(_))));

    let handlers: Vec<Box<dyn Handler>> = vec![Box::new(Slow {
        work: Duration::ZERO,
        runs: Arc::default(),
    })];
    let mut accepted = Vec::new();
    for config in [
        WorkerConfig {
            lease: Duration::ZERO,
            ..quick("w1")
        },
        // Above zero, but below the shortest lease that can be renewed every third of it.
        WorkerConfig {
            lease: Duration::from_millis(2),
            ..quick("w1")
        },
        WorkerConfig {
            beat: Duration::ZERO,
            ..quick("w1")
        },
        WorkerConfig {
            poll: Duration::ZERO,
            ..quick("w1")
        },
    ] {
        let refused = run_worker(&pool, &handlers, &config, async {}).await;
        if !matches!(refused, Err(DbError::Config(_))) {
            accepted.push(format!(
                "lease {:?}, beat {:?}, poll {:?}: {refused:?}",
                config.lease, config.beat, config.poll
            ));
        }
    }
    assert!(accepted.is_empty(), "not refused: {accepted:#?}");
}

#[tokio::test]
async fn a_worker_with_an_empty_id_is_refused() {
    let pool = anchor::connect_lazy(
        "postgres://u:p@127.0.0.1:1/none",
        &anchor::PoolConfig::new(1, Duration::from_secs(1)),
    )
    .unwrap();
    let handlers: Vec<Box<dyn Handler>> = vec![Box::new(Failing)];
    let refused = run_worker(&pool, &handlers, &quick(""), async {}).await;
    assert!(
        matches!(&refused, Err(DbError::Config(why)) if why.contains("worker id")),
        "{refused:?}"
    );
}

#[tokio::test]
async fn run_worker_fails_when_initial_heartbeat_cannot_reach_database() {
    let pool = anchor::connect_lazy(
        "postgres://u:p@127.0.0.1:1/none",
        &anchor::PoolConfig::new(1, Duration::from_millis(200)),
    )
    .unwrap();
    let handlers: Vec<Box<dyn Handler>> = vec![Box::new(Failing)];
    let result = run_worker(&pool, &handlers, &quick("w1"), async {}).await;
    assert!(matches!(result, Err(DbError::Sqlx(_))));
}
