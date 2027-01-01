//! `anchor`: the Postgres and sqlx basics every evocaslab service needs, with no schema of its own.
//!
//! | Module | What |
//! | --- | --- |
//! | [`pool`] | [`PoolConfig`] (every knob explicit), [`connect`], [`connect_lazy`], [`connect_options`] (URL forms, `TimeZone=UTC`) |
//! | [`error`] | [`DbError`], [`begin`], [`DbError::is_unique_violation`] |
//! | [`migrations`] | [`migrate`], [`head_version`], [`check_schema`] (version based), [`schema_check`] (prefixed history), [`schema_dump`], [`missing_columns`], [`SchemaError`], [`SchemaStatus`], [`is_up`] |
//! | `testing` (feature `testing`) | `TestDb`: a throwaway database per test, from a template or migrated; `upgrade_and_dump`, `assert_upgrade_matches_snapshot!`; query guards `assert_same_query_count`, `assert_foreign_keys_indexed`, `assert_time_limits`, `assert_uses_index` |
//! | `jobs` (feature `jobs`) | a job queue: `enqueue`, `claim`, leases, backoff with jitter, dead jobs, `retry` |
//! | `worker` (feature `jobs`) | `run_worker`: the loop that runs a `Handler` per kind of job |
//!
//! The consumer owns the migrations (`static MIGRATOR: Migrator = sqlx::migrate!("./migrations")`), the queries and
//! the mapping of [`DbError`] and [`SchemaError`] to its own error type; this crate gives the parts that were
//! copied between services. The one SQL file it ships, the queue's tables (`sql/jobs.sql`), is copied into the
//! consumer's migrations too: anchor applies nothing. Practices are asserted by tests in `tests/practices.rs`.
//!
//! Crate API facts (sqlx 0.9): SQL strings that are not `'static` literals must be wrapped in
//! `sqlx::AssertSqlSafe`; a `Migrator` also lists down migrations, which this crate ignores.

pub mod error;
#[cfg(feature = "jobs")]
pub mod jobs;
pub mod migrations;
pub mod pool;
#[cfg(feature = "testing")]
pub mod testing;
#[cfg(feature = "jobs")]
pub mod worker;

pub use error::{DbError, begin};
pub use migrations::{
    SchemaError, SchemaStatus, check_schema, evaluate_prefixed_versions, head_version, is_up,
    migrate, missing_columns, schema_check, schema_dump,
};
pub use pool::{PoolConfig, connect, connect_lazy, connect_options};
