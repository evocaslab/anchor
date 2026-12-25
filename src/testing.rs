//! Throwaway databases for tests (feature `testing`; dev use only).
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

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::migrate::Migrator;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection as _, PgConnection, PgPool};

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

#[cfg(test)]
mod tests {
    use super::*;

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
