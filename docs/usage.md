# Usage

anchor is a Rust library for services that keep data in PostgreSQL through [sqlx](https://github.com/launchbadge/sqlx).
It holds the parts such services otherwise copy from each other:

- `connect`: a connection pool with timeouts, for the usual forms of a PostgreSQL URL.
- `check_schema`: at start, is the database missing a migration this binary needs? A newer database passes, so a
  rolling deploy works.
- `is_up`: does the database answer within a limit, for a readiness route.
- `testing::TestDb`: a throwaway database per test (feature `testing`).
- [Job queue](#job-queue): background work saved in the same transaction as your own change, with retries (feature
  `jobs`).

sqlx itself already opens pools and applies migrations. If that is all you need, use it alone. anchor writes none of
your tables or queries. Other libraries for this, and when to pick them:
[WHY.md](../WHY.md).

## Install notes

Tags up to `v0.2.0` still name the package `anchor`: drop the `package` key when you pin one of them.

anchor pulls sqlx 0.9 with `postgres`, `migrate`, `runtime-tokio` and `tls-rustls`; the consumer adds `macros` (for
`sqlx::migrate!`) and whatever column types it needs (`uuid`, `chrono`, `json`).

## Use

| Module | What |
| --- | --- |
| `pool` | `PoolConfig::new(max, acquire_timeout)` (every knob is a field, documented values for the rest; `.with_session_timeouts(statement, idle_in_transaction)` sets PostgreSQL's `statement_timeout` and `idle_in_transaction_session_timeout` on every connection), `connect` (checks the server), `connect_lazy`, `connect_options`, `normalize_url` |
| `migrations` | `migrate`, `head_version`, `check_schema` -> `SchemaError::{Missing, Dirty, Behind, Gap, Db}`, `compare_versions` (pure), `is_up(pool, timeout)`; unreleased on `main`: `schema_check(pool, prefix, expected_min, known_max)` -> `SchemaStatus`, `evaluate_prefixed_versions` (pure), `schema_dump(pool, schema)`, `missing_columns(previous, head)` (pure) |
| `error` | `DbError` (`Sqlx`, `Migrate`, `Config`), `begin(pool)`, `DbError::is_unique_violation(constraint)` |
| `testing` (feature) | `TestDb::{from_template, migrated, empty}` + `cleanup()`, `admin_url_from_env(var)`; unreleased on `main`: `upgrade_and_dump(admin_url, from_dir, head, schema)`, `anchor::assert_upgrade_matches_snapshot!` (at the crate root), `assert_same_query_count`, `assert_foreign_keys_indexed`, `assert_time_limits`, `assert_uses_index` |
| `jobs` (feature) | `enqueue`, `enqueue_in`, `enqueue_unique`, `enqueue_unique_in`, `claim`, `extend`, `complete`, `fail`, `release`, `heartbeat`, `worker_alive`, `prune`, `list_dead`, `retry`, `Backoff`, `SCHEMA_SQL` |
| `worker` (feature `jobs`) | `run_worker(pool, handlers, config, stop)`, `trait Handler`, `WorkerConfig` |

URLs: `postgresql://`, `postgres://` and the Python forms `postgresql+psycopg://` (any `+driver`) are accepted, anything
else is an error. Every connection sets the session `TimeZone` to `UTC`.

`check_schema` compares versions, not counts: the migrations table exists, no row failed, the newest applied version
reaches the head and every embedded version is applied. A database ahead of the binary (rolling deploy) passes.

A first example is in the [README](../README.md#use-).

### Test databases

The caller names the environment variable, so no service name is baked in:

```rust,ignore
let admin = anchor::testing::admin_url_from_env("MYAPP__TEST__DATABASE_URL")?; // server where CREATE DATABASE works
let db = anchor::testing::TestDb::migrated(&admin, &MIGRATOR).await?;           // random name, migrated
// or, fast (milliseconds), from a template migrated once and not in use:
let db = anchor::testing::TestDb::from_template(&admin, "myapp_template").await?;
// db.pool, db.url (the admin URL's ?query is kept), then:
db.cleanup().await?; // also best effort in Drop, for a test that panics
```

The server is retried for twenty seconds (40 x 500 ms) for a container that is still starting.
`scripts/quality/with-postgres.sh` shows how a repo starts a throwaway server for its gate.

### Query assertions

Four one-line helpers in `anchor::testing` (feature `testing`, unreleased on `main`) guard against common PostgreSQL
performance regressions in integration tests:

```rust,ignore
use anchor::testing::{
    ForeignKeyException, assert_foreign_keys_indexed, assert_same_query_count,
    assert_time_limits, assert_uses_index,
};

// 1. N+1 guard: same `sqlx::query` count for 3 and 30 rows; prints repeated statements on failure.
assert_same_query_count(3, 30, |n| seed_rows(&db.pool, n), |()| serve_list(&db.pool)).await;

// 2. Every foreign key has a valid, non-partial covering index (named exceptions need a reason).
assert_foreign_keys_indexed(
    &db.pool,
    &[ForeignKeyException::new("events_user_id_fkey", "write-only archive")],
).await;

// 3. `statement_timeout` and `idle_in_transaction_session_timeout` are not 0.
assert_time_limits(&app_pool).await;

// 4. `EXPLAIN` uses an index and reads no whole big table (`BIG_TABLE_ROWS` = 100) on seeded data.
assert_uses_index(&db.pool, "SELECT id FROM items WHERE code = 'item-500'").await;
```

No extra third-party crate is pulled in: `assert_same_query_count` attaches a task-scoped `tracing::Subscriber`
(already a transitive dependency of `sqlx-core`), and the other three read PostgreSQL's catalogue, `pg_settings` and
`EXPLAIN (VERBOSE, FORMAT TEXT)` directly. See [WHY.md](../WHY.md) for the crates
evaluated.

### Job queue

A queue in the service's own PostgreSQL (feature `jobs`, from `v0.3.0`). A job runs at least once.

1. Add `features = ["jobs"]` to the `anchor` dependency (and add `serde_json = "1"` to your `[dependencies]` if not already present).
2. Copy [`sql/jobs.sql`](../sql/jobs.sql) into a new migration of your own (anchor applies nothing) and grant your
   runtime role access to `anchor_jobs` and `anchor_worker_heartbeats` there.
3. Enqueue, in the same transaction as the change that needs the job, and run a worker:

```rust,ignore
use anchor::jobs::{self, Job, JobError};
use anchor::worker::{Handler, HandlerFuture, WorkerConfig, run_worker};

struct SendReport;

impl Handler for SendReport {
    fn kind(&self) -> &'static str { "send_report" }

    fn run<'a>(&'a self, pool: &'a sqlx::PgPool, job: &'a Job) -> HandlerFuture<'a> {
        // Idempotent: a job can run twice. Transient errors are retried, permanent ones are not.
        Box::pin(async move { send(pool, &job.payload).await.map_err(|e| JobError::Transient(e.to_string())) })
    }
}

jobs::enqueue_in(&mut tx, "send_report", &serde_json::json!({ "report_id": 7 }), jobs::DEFAULT_MAX_ATTEMPTS).await?;

let handlers: [Box<dyn Handler>; 1] = [Box::new(SendReport)];
run_worker(&pool, &handlers, &WorkerConfig::new("worker-1"), shutdown_signal()).await?;
```

- A failed try waits a random time up to 5 s, doubling to at most 1 h (`Backoff`); after `max_attempts`, or at once
  for `JobError::Permanent`, the job is `dead`. See it with `list_dead`, put it back with `retry`.
- Call `prune(&pool, days)` from your own schedule to delete old finished jobs and stale heartbeats.
- To add a job only once, give `enqueue_unique` (or `enqueue_unique_in`) a key, such as `"report-7"`: while a job of
  that kind and key is queued or running, its id comes back and nothing is added.
- Put ids in the payload and the key, not personal data or secrets.
- Not included: cron scheduling, a dead-job screen.

## Words

One word can mean two things: what the library means, and what its callers mean.
anchor owns the first; each caller maps it to its own language.

| Word | Inside anchor | In the callers |
| --- | --- | --- |
| schema | the set of migration versions applied to the database (`check_schema` compares versions only) | tables, columns and queries: owned by the caller; anchor only offers the job queue's template |
| migration | an embedded `sqlx` version number, applied or not; down migrations are ignored | the SQL files and their meaning |
| error | `DbError` / `SchemaError`: what went wrong with the database or config | mapped to the caller's own error type and HTTP or CLI answer |
| ready | `is_up`: the server answers within a limit | the service's readiness route, which may add its own checks |
| test database | a throwaway database (`TestDb`, feature `testing`) | a fixture; the caller decides what to seed |
| job | a row of `anchor_jobs`: a kind and a JSON payload to run at least once | a task of the product (a notification, an export); the caller names the kinds |
| lease | the time a claim holds a job before another worker may take it | not a lock on the caller's own rows |
| dead | a job that gets no more tries until `retry` | what the caller alerts on or shows to a person |
| worker | one `run_worker` loop with its own id | a process or task the caller starts and stops |

## Upgrading

1. Change `version` (crates.io) or `tag = "vX.Y.Z"` (git) in the consumer's `Cargo.toml`, run `cargo update -p evocaslab-anchor`.
2. Read [CHANGELOG.md](../CHANGELOG.md) between the two tags, the **Migration** lines first.
3. Run the consumer's gate and its compatibility test; if red, stay on the old tag and file an item.

A fix needed in the library is a branch here and a new patch release, never a `[patch]` in the consumer.
