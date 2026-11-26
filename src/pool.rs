//! The pool and the database URL.

use std::str::FromStr as _;
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::error::DbError;

/// Every pool setting a service chooses. Nothing is hidden: [`connect`] applies exactly these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolConfig {
    /// Most connections the pool holds open.
    pub max_connections: u32,
    /// Connections kept open when idle (0: the pool may shrink to nothing).
    pub min_connections: u32,
    /// How long a caller waits for a free connection before it fails (bounded, never a silent queue).
    pub acquire_timeout: Duration,
    /// Close a connection idle this long; `None` never closes idle connections.
    pub idle_timeout: Option<Duration>,
    /// Close a connection this old; `None` never recycles by age.
    pub max_lifetime: Option<Duration>,
    /// PostgreSQL `statement_timeout` on every pooled connection: a longer statement is cancelled.
    /// `None` leaves the server's setting; `Some(Duration::ZERO)` turns the limit off (for a migration run).
    pub statement_timeout: Option<Duration>,
    /// PostgreSQL `idle_in_transaction_session_timeout` on every pooled connection: a session idle inside an
    /// open transaction this long is ended, which frees its locks. `None` and zero as for `statement_timeout`.
    pub idle_in_transaction_timeout: Option<Duration>,
}

/// sqlx's own idle timeout, pinned here so a sqlx upgrade cannot change it silently.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_mins(10);
/// sqlx's own maximum lifetime, pinned here for the same reason.
pub const DEFAULT_MAX_LIFETIME: Duration = Duration::from_mins(30);

impl PoolConfig {
    /// A config with the two numbers every service must decide; the rest are the documented values
    /// `min_connections` 0, `idle_timeout` [`DEFAULT_IDLE_TIMEOUT`], `max_lifetime` [`DEFAULT_MAX_LIFETIME`], and no
    /// session timeouts (set them with [`PoolConfig::with_session_timeouts`]).
    #[must_use]
    pub const fn new(max_connections: u32, acquire_timeout: Duration) -> Self {
        Self {
            max_connections,
            min_connections: 0,
            acquire_timeout,
            idle_timeout: Some(DEFAULT_IDLE_TIMEOUT),
            max_lifetime: Some(DEFAULT_MAX_LIFETIME),
            statement_timeout: None,
            idle_in_transaction_timeout: None,
        }
    }

    /// The same config with both session timeouts set, which HQ database-performance asks of every service.
    #[must_use]
    pub const fn with_session_timeouts(
        self,
        statement: Duration,
        idle_in_transaction: Duration,
    ) -> Self {
        Self {
            statement_timeout: Some(statement),
            idle_in_transaction_timeout: Some(idle_in_transaction),
            ..self
        }
    }

    /// The URL's connect options with this config's session timeouts added, in milliseconds.
    ///
    /// # Errors
    /// As [`connect_options`].
    pub fn connect_options(&self, url: &str) -> Result<PgConnectOptions, DbError> {
        let session = [
            ("statement_timeout", self.statement_timeout),
            (
                "idle_in_transaction_session_timeout",
                self.idle_in_transaction_timeout,
            ),
        ];
        Ok(connect_options(url)?.options(
            session
                .into_iter()
                .filter_map(|(name, value)| value.map(|d| (name, d.as_millis().to_string()))),
        ))
    }

    fn options(&self) -> PgPoolOptions {
        PgPoolOptions::new()
            .max_connections(self.max_connections)
            .min_connections(self.min_connections)
            .acquire_timeout(self.acquire_timeout)
            .idle_timeout(self.idle_timeout)
            .max_lifetime(self.max_lifetime)
    }
}

/// The driver prefixes Python tools write after `postgresql+` or `postgres+`.
fn strip_driver(url: &str) -> String {
    for scheme in ["postgresql", "postgres"] {
        if let Some(rest) = url.strip_prefix(scheme)
            && let Some(rest) = rest.strip_prefix('+')
            && let Some((driver, tail)) = rest.split_once("://")
            && !driver.is_empty()
            && driver
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return format!("{scheme}://{tail}");
        }
    }
    url.to_owned()
}

/// Normalizes a database URL: surrounding whitespace is trimmed and a driver suffix
/// (`postgresql+psycopg://`, `postgres+asyncpg://`) is dropped.
///
/// # Errors
/// [`DbError::Config`] when the scheme is not `postgresql://` or `postgres://` (sqlx would read the host and path
/// of any scheme, so a leftover SQLite URL must fail loudly).
pub fn normalize_url(url: &str) -> Result<String, DbError> {
    let url = strip_driver(url.trim());
    if url.starts_with("postgresql://") || url.starts_with("postgres://") {
        Ok(url)
    } else {
        Err(DbError::Config(
            "the database URL must start with postgresql:// or postgres:// (a +driver suffix is accepted)".to_owned(),
        ))
    }
}

/// Parses a database URL into connect options and forces the session `TimeZone` to `UTC`, so `timestamptz`
/// text and `now()` never depend on the server's setting.
///
/// # Errors
/// [`DbError::Config`] for a non-PostgreSQL scheme, [`DbError::Sqlx`] when the URL does not parse.
pub fn connect_options(url: &str) -> Result<PgConnectOptions, DbError> {
    Ok(PgConnectOptions::from_str(&normalize_url(url)?)?.options([("TimeZone", "UTC")]))
}

/// Opens a pool and checks that the server answers now, so a wrong URL fails at start.
///
/// # Errors
/// An invalid URL, or the server cannot be reached within the acquire timeout.
pub async fn connect(url: &str, config: &PoolConfig) -> Result<PgPool, DbError> {
    Ok(config
        .options()
        .connect_with(config.connect_options(url)?)
        .await?)
}

/// Opens a pool that connects on first use; for tests of code that may never touch the database.
///
/// # Errors
/// An invalid URL.
pub fn connect_lazy(url: &str, config: &PoolConfig) -> Result<PgPool, DbError> {
    Ok(config
        .options()
        .connect_lazy_with(config.connect_options(url)?))
}
