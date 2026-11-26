//! The error type of the database layer and the transaction helper.

use sqlx::{PgPool, Postgres, Transaction};

/// Why a database call failed.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// A query or the connection failed.
    #[error("database: {0}")]
    Sqlx(#[from] sqlx::Error),
    /// A migration failed to apply (or an applied one was edited).
    #[error("migrations: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// The configuration is unusable (a URL that is not PostgreSQL).
    #[error("database configuration: {0}")]
    Config(String),
}

impl DbError {
    /// Whether this is a unique-constraint violation of the constraint named `constraint`.
    ///
    /// Postgres names a unique index `<table>_<column>_key` unless the migration names it; use the name the
    /// migration gives. Any other error, or another constraint, is `false`.
    #[must_use]
    pub fn is_unique_violation(&self, constraint: &str) -> bool {
        match self {
            Self::Sqlx(sqlx::Error::Database(error)) => {
                error.is_unique_violation() && error.constraint() == Some(constraint)
            }
            Self::Sqlx(_) | Self::Migrate(_) | Self::Config(_) => false,
        }
    }

    /// Whether this is a unique-constraint violation of any constraint.
    #[must_use]
    pub fn is_any_unique_violation(&self) -> bool {
        matches!(self, Self::Sqlx(sqlx::Error::Database(error)) if error.is_unique_violation())
    }
}

/// Starts a transaction; it rolls back when dropped without `commit`.
///
/// # Errors
/// When no connection can be acquired within the pool's acquire timeout, or the server refuses.
pub async fn begin(pool: &PgPool) -> Result<Transaction<'static, Postgres>, DbError> {
    Ok(pool.begin().await?)
}
