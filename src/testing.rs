//! Throwaway databases and query-quality assertions for tests (feature `testing`; dev use only).
//!
//! ## Throwaway databases
//!
//! The caller names the environment variable that holds the admin URL (a server where `CREATE DATABASE` is
//! allowed), so one crate serves every service: [`admin_url_from_env`]. Two ways to get a database:
//!
//! - [`TestDb::from_template`]: `CREATE DATABASE .. TEMPLATE <template>`, milliseconds, for a template migrated once
//!   (the clone fails while anyone is connected to the template: never test on it).
//! - [`TestDb::migrated`]: an empty database, then the consumer's migrator runs.
//!
//! [`TestDb::cleanup`] drops the database; [`Drop`] does the same best effort (a helper thread, so it also works
//! inside a runtime, and capped at a few seconds) for tests that panic. A killed run's databases go with its throwaway server.
//!
//! ## Query assertions
//!
//! Four one-line assertions catch common PostgreSQL regressions in integration tests:
//!
//! - [`assert_same_query_count`]: counts sqlx's `sqlx::query` tracing events at a small and a large row count
//!   (for example 3 and 30) and fails with the repeated statement when an N+1 loop creeps in.
//! - [`assert_foreign_keys_indexed`]: reads `pg_catalog.pg_constraint` and `pg_catalog.pg_index` to verify every
//!   foreign key has a valid, non-partial covering index on its leading key columns, accepting named
//!   [`ForeignKeyException`] entries that state a reason.
//! - [`assert_time_limits`]: reads `pg_catalog.pg_settings` and verifies `statement_timeout` and
//!   `idle_in_transaction_session_timeout` are not `0`.
//! - [`assert_uses_index`]: runs `ANALYZE` (best effort) and `EXPLAIN (VERBOSE, FORMAT TEXT)` on data the test
//!   seeded, failing when the plan uses no index or sequentially scans a table of at least [`BIG_TABLE_ROWS`] rows.
//!
//! ### Why no external crate is pulled in
//!
//! Evaluated against crates.io on 2027-01-01: `hotpath` is a runtime performance/memory/SQL profiler with live
//! telemetry rather than a minimal test assertion helper; `explainsql` is an interactive terminal diagnostic tool;
//! `explained` wraps `EXPLAIN` through a helper SQL function and covers neither query counting, foreign-key
//! catalogues nor session timeouts. Implementing all four directly here reuses `sqlx` and `tracing` (already a
//! transitive dependency of `sqlx-core`) with zero extra crates.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::migrate::Migrator;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection as _, PgConnection, PgPool};
use tracing::instrument::WithSubscriber as _;
use tracing::level_filters::LevelFilter;
use tracing::subscriber::Interest;

use crate::error::DbError;
use crate::pool::{PoolConfig, connect, connect_options};

/// Attempts to reach the server (it may still be starting): 40 x 500 ms, twenty seconds.
pub const CONNECT_ATTEMPTS: u32 = 40;
/// Pause between attempts.
pub const CONNECT_DELAY: Duration = Duration::from_millis(500);

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Why a test database could not be made.
#[derive(Debug, thiserror::Error)]
pub enum TestDbError {
    /// The variable naming the admin URL is not set.
    #[error(
        "{0} is not set: point it at a throwaway PostgreSQL server (the repo's with-postgres script starts one)"
    )]
    NoServer(String),
    /// The server never became reachable.
    #[error("the test database server is not reachable: {0}")]
    Unreachable(sqlx::Error),
    /// A database call failed.
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<sqlx::Error> for TestDbError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error.into())
    }
}

/// The admin URL from the environment variable `var`.
///
/// # Errors
/// [`TestDbError::NoServer`] when it is unset or empty.
pub fn admin_url_from_env(var: &str) -> Result<String, TestDbError> {
    match std::env::var(var) {
        Ok(url) if !url.trim().is_empty() => Ok(url),
        _ => Err(TestDbError::NoServer(var.to_owned())),
    }
}

/// `url` with its database name replaced by `name`, the `?query` part kept.
#[must_use]
pub fn with_database(url: &str, name: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    // Cut after the authority: the last `/` that follows `://` and the host part.
    let scheme_end = base.find("://").map_or(0, |i| i + 3);
    let root = match base[scheme_end..].rfind('/') {
        Some(i) => &base[..scheme_end + i],
        None => base,
    };
    query.map_or_else(
        || format!("{root}/{name}"),
        |q| format!("{root}/{name}?{q}"),
    )
}

/// A SQL identifier, quoted (identifiers cannot be bound).
#[must_use]
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn unique_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        "anchor_test_{}_{nanos}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// Runs `attempt` up to `attempts` times, pausing `delay` after each failure; returns the last error.
///
/// # Errors
/// The error of the final attempt.
pub async fn retry<T, E, F, Fut>(attempts: u32, delay: Duration, mut attempt: F) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let mut tries = 1;
    loop {
        match attempt().await {
            Ok(value) => return Ok(value),
            Err(error) if tries >= attempts => return Err(error),
            Err(_) => {
                tries += 1;
                tokio::time::sleep(delay).await;
            }
        }
    }
}

/// Attempts the best-effort drop in [`Drop`] makes: the server was reachable when the database was made, so a
/// short retry is enough and a gone server must not hold a test for twenty seconds.
const DROP_ATTEMPTS: u32 = 3;
/// Pause between the drop attempts.
const DROP_DELAY: Duration = Duration::from_millis(100);
/// Hard cap for the whole drop in [`Drop`], connect and statement together.
const DROP_BUDGET: Duration = Duration::from_secs(5);

/// One connection to the server's maintenance database, where `CREATE DATABASE` and `DROP DATABASE` run.
async fn maintenance_connection(
    admin_url: &str,
    attempts: u32,
    delay: Duration,
) -> Result<PgConnection, TestDbError> {
    let options: PgConnectOptions = connect_options(admin_url)?;
    retry(attempts, delay, || PgConnection::connect_with(&options))
        .await
        .map_err(TestDbError::Unreachable)
}

async fn run_admin(admin_url: &str, statement: String) -> Result<(), TestDbError> {
    run_admin_with(admin_url, statement, CONNECT_ATTEMPTS, CONNECT_DELAY).await
}

async fn run_admin_with(
    admin_url: &str,
    statement: String,
    attempts: u32,
    delay: Duration,
) -> Result<(), TestDbError> {
    let mut admin = maintenance_connection(admin_url, attempts, delay).await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
        .execute(&mut admin)
        .await?;
    admin.close().await?;
    Ok(())
}

/// A database that exists for one test.
#[derive(Debug)]
pub struct TestDb {
    /// Its pool (4 connections; use [`TestDb::url`] with `anchor::connect` for a different one).
    pub pool: PgPool,
    /// Its connection URL, with the admin URL's `?query` kept: for a second pool (a "restart") or a child process.
    pub url: String,
    name: String,
    admin_url: String,
    dropped: bool,
}

impl TestDb {
    async fn create(admin_url: &str, template: Option<&str>) -> Result<Self, TestDbError> {
        let name = unique_name();
        let statement = match template {
            Some(source) => format!(
                "CREATE DATABASE {} TEMPLATE {}",
                quote_ident(&name),
                quote_ident(source)
            ),
            None => format!("CREATE DATABASE {}", quote_ident(&name)),
        };
        run_admin(admin_url, statement).await?;
        let url = with_database(admin_url, &name);
        let pool = connect(&url, &PoolConfig::new(4, Duration::from_secs(10))).await?;
        Ok(Self {
            pool,
            url,
            name,
            admin_url: admin_url.to_owned(),
            dropped: false,
        })
    }

    /// A fresh clone of the already-migrated database `template_db` on the server at `admin_url`.
    ///
    /// # Errors
    /// The server is unreachable, the template is missing or in use, or the clone cannot be opened.
    pub async fn from_template(admin_url: &str, template_db: &str) -> Result<Self, TestDbError> {
        Self::create(admin_url, Some(template_db)).await
    }

    /// A fresh database on the server at `admin_url`, migrated with `migrator`.
    ///
    /// # Errors
    /// The server is unreachable or a migration fails.
    pub async fn migrated(
        admin_url: &str,
        migrator: &'static Migrator,
    ) -> Result<Self, TestDbError> {
        let db = Self::create(admin_url, None).await?;
        crate::migrations::migrate(&db.pool, migrator).await?;
        Ok(db)
    }

    /// A fresh database with no tables (to test the unmigrated case).
    ///
    /// # Errors
    /// The server is unreachable.
    pub async fn empty(admin_url: &str) -> Result<Self, TestDbError> {
        Self::create(admin_url, None).await
    }

    /// The generated database name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    fn drop_statement(&self) -> String {
        format!(
            "DROP DATABASE IF EXISTS {} WITH (FORCE)",
            quote_ident(&self.name)
        )
    }

    /// Closes the pool and drops the database (open sessions are terminated).
    ///
    /// # Errors
    /// The server is unreachable or refuses.
    pub async fn cleanup(mut self) -> Result<(), TestDbError> {
        self.dropped = true;
        self.pool.close().await;
        run_admin(&self.admin_url, self.drop_statement()).await
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        if self.dropped {
            return;
        }
        let admin_url = self.admin_url.clone();
        let statement = self.drop_statement();
        // A fresh runtime on its own thread: `Drop` may run inside a runtime, where blocking is not allowed.
        // Best effort: a failure leaves the database for the throwaway server to take with it.
        let _ = std::thread::spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                // `timeout` must be created inside the runtime, hence the async block.
                let _ = runtime.block_on(async {
                    tokio::time::timeout(
                        DROP_BUDGET,
                        run_admin_with(&admin_url, statement, DROP_ATTEMPTS, DROP_DELAY),
                    )
                    .await
                });
            }
        })
        .join();
    }
}

async fn upgrade_and_dump_in(
    pool: &PgPool,
    from_dir: &Path,
    head: &'static Migrator,
    schema: &str,
) -> Result<String, TestDbError> {
    let base = Migrator::new(from_dir).await.map_err(DbError::from)?;
    base.run(pool).await.map_err(DbError::from)?;
    crate::migrations::migrate(pool, head).await?;
    Ok(crate::migrations::schema_dump(pool, schema).await?)
}

/// Builds a throwaway database, applies the migrations in `from_dir` (for example the migration files extracted
/// from a previous release tag with `git archive <tag> migrations | tar -x -C <dir>` or `git show`), applies
/// `head`, and returns the deterministic [`crate::migrations::schema_dump`] of `schema`.
///
/// The throwaway database is cleaned up before returning.
///
/// # Errors
/// The server is unreachable, reading `from_dir` fails, a migration fails, or dumping the schema fails.
pub async fn upgrade_and_dump(
    admin_url: &str,
    from_dir: &Path,
    head: &'static Migrator,
    schema: &str,
) -> Result<String, TestDbError> {
    let db = TestDb::empty(admin_url).await?;
    let dump = upgrade_and_dump_in(&db.pool, from_dir, head, schema).await;
    let cleanup = db.cleanup().await;
    match (dump, cleanup) {
        (Ok(text), Ok(())) => Ok(text),
        (Err(err), _) | (Ok(_), Err(err)) => Err(err),
    }
}

/// Asserts that migrating a throwaway database from `from_dir` to `head` matches the committed `snapshot`.
///
/// Arguments: `(admin_url, from_dir, head_migrator, schema, expected_snapshot)`.
#[macro_export]
macro_rules! assert_upgrade_matches_snapshot {
    ($admin_url:expr, $from_dir:expr, $head:expr, $schema:expr, $snapshot:expr $(,)?) => {{
        let actual = $crate::testing::upgrade_and_dump($admin_url, $from_dir, $head, $schema)
            .await
            .unwrap_or_else(|err| panic!("upgrade_and_dump failed: {err}"));
        let expected: &str = $snapshot;
        assert_eq!(
            actual.trim_end(),
            expected.trim_end(),
            "upgraded schema dump does not match committed head snapshot"
        );
    }};
}

/// Recorded `sqlx::query` statements captured during a [`count_queries`] run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryReport {
    statements: Vec<String>,
}

impl QueryReport {
    /// Number of `sqlx::query` events observed.
    #[must_use]
    pub fn count(&self) -> usize {
        self.statements.len()
    }

    /// Normalized SQL text of each observed query, in execution order.
    #[must_use]
    pub fn statements(&self) -> &[String] {
        &self.statements
    }
}

#[derive(Default)]
struct StatementVisitor {
    statement: Option<String>,
    summary: Option<String>,
}

impl tracing::field::Visit for StatementVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "db.statement" => self.statement = Some(value.to_owned()),
            "summary" => self.summary = Some(value.to_owned()),
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "db.statement" => self.statement = Some(format!("{value:?}")),
            "summary" => self.summary = Some(format!("{value:?}")),
            _ => {}
        }
    }
}

/// Picks the full `db.statement` when sqlx populated it, falling back to `summary` (sqlx leaves `db.statement`
/// empty for short statements that fit in `summary`), and collapses whitespace into single spaces.
fn normalize_statement(statement: Option<&str>, summary: Option<&str>) -> String {
    let raw = statement
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| summary.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("<unknown>");
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct QueryCollector {
    statements: Arc<Mutex<Vec<String>>>,
}

impl tracing::Subscriber for QueryCollector {
    fn register_callsite(&self, metadata: &'static tracing::Metadata<'static>) -> Interest {
        if metadata.target() == "sqlx::query" {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "sqlx::query"
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let mut visitor = StatementVisitor::default();
        event.record(&mut visitor);
        let sql = normalize_statement(visitor.statement.as_deref(), visitor.summary.as_deref());
        let mut guard = self
            .statements
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.push(sql);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// Two dispatchers that record nothing and live as long as the process. While only one dispatcher is registered,
/// `tracing` asks just the current thread's default whether a log point is wanted, so a parallel test that reaches
/// sqlx's first would cache "never" and the collector would miss it.
static SHARED_INTEREST: LazyLock<[tracing::Dispatch; 2]> = LazyLock::new(|| {
    [(); 2].map(|()| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()))
});

/// Runs `future` under a task-scoped tracing subscriber that records every `sqlx::query` event.
///
/// Safe to use in parallel tests: the subscriber is attached only to `future` (including in-process handlers such
/// as axum `oneshot` calls). Detached `tokio::spawn` tasks are not counted unless they inherit the current
/// subscriber.
pub async fn count_queries<T, Fut: Future<Output = T>>(future: Fut) -> (T, QueryReport) {
    LazyLock::force(&SHARED_INTEREST);
    let statements = Arc::new(Mutex::new(Vec::new()));
    let collector = QueryCollector {
        statements: Arc::clone(&statements),
    };
    let output = future.with_subscriber(collector).await;
    let recorded = statements
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let statements = recorded;
    (output, QueryReport { statements })
}

/// Compares the statements recorded for `small` and `large` rows.
///
/// # Errors
/// A diagnostic naming the repeated or changed statements when the counts differ, or when neither run executed a
/// query (which would otherwise mask disabled sqlx statement logging).
pub fn check_query_counts(
    small: usize,
    small_statements: &[String],
    large: usize,
    large_statements: &[String],
) -> Result<(), String> {
    if small_statements.is_empty() && large_statements.is_empty() {
        return Err(format!(
            "no sqlx::query events were recorded for {small} or {large} rows; \
             check that the code queries PostgreSQL and sqlx statement logging is enabled"
        ));
    }
    if small_statements.len() == large_statements.len() {
        return Ok(());
    }
    let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for sql in small_statements {
        counts.entry(sql.as_str()).or_default().0 += 1;
    }
    for sql in large_statements {
        counts.entry(sql.as_str()).or_default().1 += 1;
    }
    let mut diffs: Vec<(&str, usize, usize)> = counts
        .into_iter()
        .filter(|(_, (before, after))| before != after)
        .map(|(sql, (before, after))| (sql, before, after))
        .collect();
    diffs.sort_by(|a, b| {
        b.2.saturating_sub(b.1)
            .cmp(&a.2.saturating_sub(a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(b.0))
    });
    let mut message = format!(
        "query count changed with input size: {} queries for {small} rows, {} queries for {large} rows",
        small_statements.len(),
        large_statements.len()
    );
    if !diffs.is_empty() {
        message.push_str("\nrepeated statements:");
        for (sql, before, after) in diffs {
            let _ = write!(message, "\n  {before} -> {after}: {sql}");
        }
    }
    Err(message)
}

/// Asserts that `run` executes the same number of `sqlx::query` statements for `small` rows as for `large` rows
/// (for example `3` and `30`), catching N+1 query loops.
///
/// `setup(n)` prepares the database or context for `n` rows without being counted, and returns a value passed to
/// `run(ctx)` whose sqlx queries are counted.
///
/// # Panics
/// When the two runs execute a different number of queries (printing the repeated statements) or when neither run
/// records any `sqlx::query` event.
pub async fn assert_same_query_count<Ctx, T, Setup, SetupFut, Run, RunFut>(
    small: usize,
    large: usize,
    mut setup: Setup,
    mut run: Run,
) where
    Setup: FnMut(usize) -> SetupFut,
    SetupFut: Future<Output = Ctx>,
    Run: FnMut(Ctx) -> RunFut,
    RunFut: Future<Output = T>,
{
    let small_ctx = setup(small).await;
    let (_, small_report) = count_queries(run(small_ctx)).await;
    let large_ctx = setup(large).await;
    let (_, large_report) = count_queries(run(large_ctx)).await;
    if let Err(message) = check_query_counts(
        small,
        small_report.statements(),
        large,
        large_report.statements(),
    ) {
        panic!("{message}");
    }
}

/// A foreign key constraint whose referencing columns lack a valid, non-partial covering index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnindexedForeignKey {
    /// Schema owning the referencing table.
    pub schema: String,
    /// Name of the referencing table.
    pub table: String,
    /// PostgreSQL constraint name (`pg_constraint.conname`).
    pub constraint: String,
    /// Referencing column names in constraint order.
    pub columns: Vec<String>,
}

/// A foreign key constraint intentionally left without a covering index, with the reason why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForeignKeyException<'a> {
    /// The PostgreSQL constraint name (`pg_constraint.conname`), for example `notes_user_id_fkey`, or
    /// `schema.table.constraint` where several tables have a constraint of that name.
    pub constraint: &'a str,
    /// Why this foreign key needs no covering index (must be non-empty).
    pub reason: &'a str,
}

impl<'a> ForeignKeyException<'a> {
    /// Declares a named foreign-key exception with a reason.
    #[must_use]
    pub const fn new(constraint: &'a str, reason: &'a str) -> Self {
        Self { constraint, reason }
    }
}

/// Reads `pg_catalog.pg_constraint` and `pg_catalog.pg_index` for every foreign key in non-system schemas that
/// lacks a valid, ready, non-partial index whose leading key columns match the foreign key columns.
///
/// # Errors
/// [`DbError`] when querying the PostgreSQL catalogue fails.
pub async fn unindexed_foreign_keys(pool: &PgPool) -> Result<Vec<UnindexedForeignKey>, DbError> {
    type Row = (String, String, String, Vec<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT
             n.nspname::text,
             rel.relname::text,
             c.conname::text,
             ARRAY(
                 SELECT a.attname::text
                 FROM unnest(c.conkey) WITH ORDINALITY AS k(attnum, ord)
                 JOIN pg_catalog.pg_attribute a
                   ON a.attrelid = c.conrelid AND a.attnum = k.attnum
                 ORDER BY k.ord
             )
         FROM pg_catalog.pg_constraint c
         JOIN pg_catalog.pg_class rel ON rel.oid = c.conrelid
         JOIN pg_catalog.pg_namespace n ON n.oid = rel.relnamespace
         WHERE c.contype = 'f'
           AND n.nspname NOT IN ('pg_catalog', 'information_schema')
           AND n.nspname NOT LIKE 'pg\\_%' ESCAPE '\\'
           AND NOT EXISTS (
               SELECT 1
               FROM pg_catalog.pg_index i
               WHERE i.indrelid = c.conrelid
                 AND i.indisvalid
                 AND i.indisready
                 AND i.indpred IS NULL
                 AND i.indnkeyatts >= cardinality(c.conkey)
                 AND (string_to_array(i.indkey::text, ' ')::int2[])[1:cardinality(c.conkey)] @> c.conkey
                 AND c.conkey @> (string_to_array(i.indkey::text, ' ')::int2[])[1:cardinality(c.conkey)]
           )
         ORDER BY n.nspname, rel.relname, c.conname",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(schema, table, constraint, columns)| UnindexedForeignKey {
            schema,
            table,
            constraint,
            columns,
        })
        .collect())
}

/// Evaluates `unindexed` foreign keys against named `exceptions` (each requiring a non-empty constraint name and
/// reason).
///
/// # Errors
/// A diagnostic when an exception is blank, when its bare name fits several unindexed foreign keys, or when any
/// unindexed foreign key is not excepted.
pub fn check_unindexed_foreign_keys(
    unindexed: &[UnindexedForeignKey],
    exceptions: &[ForeignKeyException<'_>],
) -> Result<(), String> {
    let mut excepted = BTreeSet::new();
    for exception in exceptions {
        let name = exception.constraint.trim();
        if name.is_empty() {
            return Err("foreign key exception must name a constraint".to_owned());
        }
        if exception.reason.trim().is_empty() {
            return Err(format!("exception for {name:?} needs a reason"));
        }
        if unindexed.iter().filter(|fk| fk.constraint == name).count() > 1 {
            return Err(format!(
                "exception {name:?} fits several foreign keys: name it as schema.table.constraint"
            ));
        }
        excepted.insert(name);
    }
    let missing: Vec<&UnindexedForeignKey> = unindexed
        .iter()
        .filter(|fk| {
            let qualified = format!("{}.{}.{}", fk.schema, fk.table, fk.constraint);
            !excepted.contains(fk.constraint.as_str()) && !excepted.contains(qualified.as_str())
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let mut message = format!(
        "found {} unindexed foreign key(s) (add a covering index or list a ForeignKeyException):",
        missing.len()
    );
    for fk in missing {
        let cols = fk.columns.join(", ");
        let _ = write!(
            message,
            "\n  {}.{} ({cols}) constraint {}",
            fk.schema, fk.table, fk.constraint
        );
    }
    Err(message)
}

/// Asserts that every foreign key in the database has a valid, non-partial covering index on its leading key
/// columns, except those listed in `exceptions` with a non-empty reason.
///
/// # Panics
/// When reading the PostgreSQL catalogue fails, an exception lacks a constraint name or reason, or any unindexed
/// foreign key is not listed in `exceptions`.
pub async fn assert_foreign_keys_indexed(pool: &PgPool, exceptions: &[ForeignKeyException<'_>]) {
    let unindexed = unindexed_foreign_keys(pool)
        .await
        .unwrap_or_else(|err| panic!("assert_foreign_keys_indexed failed: {err}"));
    if let Err(message) = check_unindexed_foreign_keys(&unindexed, exceptions) {
        panic!("{message}");
    }
}

/// Session time limits reported by PostgreSQL (`statement_timeout` and `idle_in_transaction_session_timeout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTimeLimits {
    /// `statement_timeout` (`Duration::ZERO` disables the limit).
    pub statement_timeout: Duration,
    /// `idle_in_transaction_session_timeout` (`Duration::ZERO` disables the limit).
    pub idle_in_transaction_timeout: Duration,
}

/// Reads `statement_timeout` and `idle_in_transaction_session_timeout` from `pg_catalog.pg_settings`.
///
/// # Errors
/// [`DbError`] when querying `pg_catalog.pg_settings` fails or returns an unparseable value.
pub async fn session_time_limits(pool: &PgPool) -> Result<SessionTimeLimits, DbError> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT name::text, setting::text
         FROM pg_catalog.pg_settings
         WHERE name IN ('statement_timeout', 'idle_in_transaction_session_timeout')",
    )
    .fetch_all(pool)
    .await?;
    let mut statement_ms: Option<u64> = None;
    let mut idle_ms: Option<u64> = None;
    for (name, setting) in rows {
        let ms: u64 = setting.parse().map_err(|err| {
            DbError::Config(format!(
                "unexpected pg_settings value for {name}: {setting:?} ({err})"
            ))
        })?;
        match name.as_str() {
            "statement_timeout" => statement_ms = Some(ms),
            "idle_in_transaction_session_timeout" => idle_ms = Some(ms),
            _ => {}
        }
    }
    let statement_timeout = Duration::from_millis(statement_ms.ok_or_else(|| {
        DbError::Config("pg_settings did not report statement_timeout".to_owned())
    })?);
    let idle_in_transaction_timeout = Duration::from_millis(idle_ms.ok_or_else(|| {
        DbError::Config("missing idle_in_transaction_session_timeout".to_owned())
    })?);
    Ok(SessionTimeLimits {
        statement_timeout,
        idle_in_transaction_timeout,
    })
}

/// Checks that both `statement_timeout` and `idle_in_transaction_session_timeout` are non-zero.
///
/// # Errors
/// A diagnostic naming every disabled limit.
pub fn check_time_limits(limits: SessionTimeLimits) -> Result<(), String> {
    let mut disabled = Vec::new();
    if limits.statement_timeout.is_zero() {
        disabled.push("statement_timeout is 0");
    }
    if limits.idle_in_transaction_timeout.is_zero() {
        disabled.push("idle_in_transaction_session_timeout is 0");
    }
    if disabled.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "PostgreSQL session time limits are disabled ({}); configure PoolConfig::with_session_timeouts",
            disabled.join(", ")
        ))
    }
}

/// Asserts that `pool` enforces non-zero `statement_timeout` and `idle_in_transaction_session_timeout`.
///
/// # Panics
/// When reading `pg_catalog.pg_settings` fails or either limit is `0`.
pub async fn assert_time_limits(pool: &PgPool) {
    let limits = session_time_limits(pool)
        .await
        .unwrap_or_else(|err| panic!("assert_time_limits failed to read pg_settings: {err}"));
    if let Err(message) = check_time_limits(limits) {
        panic!("{message}");
    }
}

/// Minimum estimated rows for a table to count as "big" in [`assert_uses_index`]: PostgreSQL legitimately uses a
/// sequential scan on tiny lookup tables (a few rows on a single page) even when every large table uses an index.
pub const BIG_TABLE_ROWS: usize = 100;

/// Summary of index and sequential scans extracted from PostgreSQL `EXPLAIN (FORMAT TEXT)` lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSummary {
    /// Whether the plan contains at least one `Index Scan`, `Index Only Scan`, or `Bitmap Index Scan`.
    pub uses_index: bool,
    /// Sorted, deduplicated relation names read by a `Seq Scan` or `Parallel Seq Scan`.
    pub seq_scans: Vec<String>,
}

/// Extracts the first SQL relation name (optionally `schema.table`, optionally double-quoted) from the text
/// following `Seq Scan on ` in a PostgreSQL `EXPLAIN (FORMAT TEXT)` line.
fn extract_relation_name(rest: &str) -> Option<String> {
    fn take_part(input: &str) -> Option<(&str, &str)> {
        if let Some(after_open) = input.strip_prefix('"') {
            let mut chars = after_open.char_indices().peekable();
            while let Some((idx, ch)) = chars.next() {
                if ch == '"' {
                    if chars.peek().is_some_and(|(_, next)| *next == '"') {
                        let _ = chars.next();
                    } else {
                        let end = 1 + idx + 1;
                        return Some((&input[..end], &input[end..]));
                    }
                }
            }
            None
        } else {
            let end = input
                .find(|c: char| c.is_ascii_whitespace() || c == '(' || c == '.')
                .unwrap_or(input.len());
            if end == 0 {
                None
            } else {
                Some((&input[..end], &input[end..]))
            }
        }
    }

    let trimmed = rest.trim_start();
    let (first, tail) = take_part(trimmed)?;
    if let Some(after_dot) = tail.strip_prefix('.') {
        let (second, _) = take_part(after_dot)?;
        Some(format!("{first}.{second}"))
    } else {
        Some(first.to_owned())
    }
}

/// Parses PostgreSQL `EXPLAIN (FORMAT TEXT)` lines into a [`PlanSummary`].
#[must_use]
pub fn parse_explain_plan(lines: &[String]) -> PlanSummary {
    let mut uses_index = false;
    let mut seq_scans = BTreeSet::new();
    for line in lines {
        let trimmed = line.trim_start();
        let node = trimmed.strip_prefix("->").map_or(trimmed, str::trim_start);
        if node.starts_with("Index Scan")
            || node.starts_with("Index Only Scan")
            || node.starts_with("Bitmap Index Scan")
            || node.starts_with("Parallel Index Scan")
            || node.starts_with("Parallel Index Only Scan")
        {
            uses_index = true;
        }
        if let Some(rest) = node
            .strip_prefix("Seq Scan on ")
            .or_else(|| node.strip_prefix("Parallel Seq Scan on "))
            && let Some(relation) = extract_relation_name(rest)
        {
            seq_scans.insert(relation);
        }
    }
    PlanSummary {
        uses_index,
        seq_scans: seq_scans.into_iter().collect(),
    }
}

/// Checks an `EXPLAIN (FORMAT TEXT)` plan against the estimated row counts of any sequentially scanned tables.
///
/// # Errors
/// A diagnostic containing the full plan when no index scan appears or when any sequentially scanned table has at
/// least `big_table_rows` (or unknown) rows.
pub fn check_plan_uses_index(
    sql: &str,
    plan_lines: &[String],
    table_rows: &[(String, Option<u64>)],
    big_table_rows: usize,
) -> Result<(), String> {
    let summary = parse_explain_plan(plan_lines);
    let threshold = u64::try_from(big_table_rows).unwrap_or(u64::MAX);
    let mut problems = Vec::new();
    for table in &summary.seq_scans {
        let rows = table_rows
            .iter()
            .find(|(name, _)| name == table)
            .and_then(|(_, count)| *count);
        match rows {
            Some(count) if count >= threshold => {
                let msg = format!("sequential scan on big table `{table}` (~{count} rows)");
                problems.push(msg);
            }
            None => {
                problems.push(format!(
                    "sequential scan on `{table}` (row count unknown; run ANALYZE or seed rows)"
                ));
            }
            Some(_) => {}
        }
    }
    if !summary.uses_index {
        let msg = "plan contains no index scan (add an index or seed more rows)";
        problems.push(msg.to_owned());
    }
    if problems.is_empty() {
        return Ok(());
    }
    let mut message = format!(
        "query plan does not use an index without scanning a big table:\n- {}\nSQL: {sql}\nplan:",
        problems.join("\n- ")
    );
    for line in plan_lines {
        let _ = write!(message, "\n  {line}");
    }
    Err(message)
}

/// Asserts that PostgreSQL's `EXPLAIN (VERBOSE, FORMAT TEXT)` plan for `sql` uses an index and reads no whole big
/// table (at least [`BIG_TABLE_ROWS`] rows) on the data the test seeded. A failure names a table as `schema.table`.
///
/// Runs `ANALYZE` (best effort) first so planner statistics reflect freshly inserted test rows. Pass a complete
/// SQL statement with literal values (no unbound `$1` parameters); `EXPLAIN` plans without executing, so data is
/// not modified.
///
/// # Panics
/// When `sql` is empty, `EXPLAIN` fails, the plan contains no index scan, or it sequentially scans a big table.
pub async fn assert_uses_index(pool: &PgPool, sql: &str) {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    assert!(!trimmed.is_empty(), "assert_uses_index: SQL is empty");
    let _ = sqlx::query("ANALYZE").execute(pool).await;
    // VERBOSE names each scanned table with its schema, so `to_regclass` cannot pick a namesake.
    let explain_sql = format!("EXPLAIN (VERBOSE, FORMAT TEXT) {trimmed}");
    let plan_lines: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(explain_sql))
        .fetch_all(pool)
        .await
        .unwrap_or_else(|err| panic!("assert_uses_index: EXPLAIN failed for `{trimmed}`: {err}"));
    let summary = parse_explain_plan(&plan_lines);
    let mut table_rows = Vec::with_capacity(summary.seq_scans.len());
    for relation in &summary.seq_scans {
        let estimate: Option<Option<i64>> = sqlx::query_scalar(
            "SELECT CASE WHEN c.reltuples < 0 THEN NULL ELSE c.reltuples::bigint END
             FROM pg_catalog.pg_class c
             WHERE c.oid = to_regclass($1)",
        )
        .bind(relation)
        .fetch_optional(pool)
        .await
        .unwrap_or_else(|err| {
            panic!("assert_uses_index: failed to read pg_class for `{relation}`: {err}")
        });
        let rows = estimate.flatten().and_then(|n| u64::try_from(n).ok());
        table_rows.push((relation.clone(), rows));
    }
    if let Err(message) = check_plan_uses_index(trimmed, &plan_lines, &table_rows, BIG_TABLE_ROWS) {
        panic!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn count_queries_records_a_statement_whose_log_point_another_thread_reached_first() {
        fn log() {
            tracing::debug!(target: "sqlx::query", summary = "SELECT 1");
        }
        let ((), report) = count_queries(async {
            // A parallel test: its thread has no subscriber and registers the log point first.
            assert!(std::thread::spawn(log).join().is_ok());
            log();
        })
        .await;
        assert_eq!(report.statements(), ["SELECT 1"]);
    }

    #[test]
    fn normalize_statement_prefers_full_statement_and_falls_back_to_summary() {
        assert_eq!(
            normalize_statement(Some("  SELECT id\n  FROM users\n"), Some("SELECT id …")),
            "SELECT id FROM users"
        );
        assert_eq!(normalize_statement(Some(""), Some("SELECT 1")), "SELECT 1");
        assert_eq!(normalize_statement(None, None), "<unknown>");
    }

    #[test]
    fn extract_relation_name_handles_aliases_schemas_and_quotes() {
        assert_eq!(
            extract_relation_name("notes  (cost=0.00..22.50 rows=1 width=8)").as_deref(),
            Some("notes")
        );
        assert_eq!(
            extract_relation_name("public.notes n  (cost=0.00..22.50)").as_deref(),
            Some("public.notes")
        );
        assert_eq!(
            extract_relation_name("\"My Schema\".\"My \"\"Table\"\"\" t  (cost=0.00..1.00)")
                .as_deref(),
            Some("\"My Schema\".\"My \"\"Table\"\"\"")
        );
        assert_eq!(extract_relation_name(""), None);
        assert_eq!(extract_relation_name("\"unterminated"), None);
    }

    #[test]
    fn dropping_a_database_whose_server_is_gone_returns_quickly() {
        // Port 1 refuses connections: the cleanup can never succeed, so `Drop` must give up fast.
        let admin_url = "postgres://u:p@127.0.0.1:1/postgres";
        let url = with_database(admin_url, "gone");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let pool = runtime
            .block_on(async {
                crate::pool::connect_lazy(&url, &PoolConfig::new(1, Duration::from_secs(1)))
            })
            .unwrap();
        let db = TestDb {
            pool,
            url,
            name: "gone".to_owned(),
            admin_url: admin_url.to_owned(),
            dropped: false,
        };
        let started = std::time::Instant::now();
        drop(db);
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "Drop took {:?}",
            started.elapsed()
        );
    }
}
