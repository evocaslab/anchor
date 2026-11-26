//! Applying migrations and checking that a database matches the binary.
//!
//! The consumer embeds its migrations (`static MIGRATOR: Migrator = sqlx::migrate!("./migrations")`) and passes
//! that `&'static Migrator` to every function here. Only the release step calls [`migrate`]; the server calls
//! [`check_schema`] at start and refuses to run on a database that is not at its head
//! ([HQ db-migrations](https://github.com/evocaslab/hq/blob/main/practices/db-migrations.md)).

use std::time::Duration;

use sqlx::PgPool;
use sqlx::migrate::Migrator;

use crate::error::DbError;

/// Why a database does not match the binary's migrations.
#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    /// The migrations table does not exist: the database was never migrated.
    #[error("the database was never migrated; run the migrate command")]
    Missing,
    /// A migration is recorded as failed half-way (the first such version).
    #[error("migration {version} failed half-way; restore the backup and run the migrate command")]
    Dirty {
        /// The failed version.
        version: i64,
    },
    /// The newest applied version is older than the binary's head.
    #[error(
        "the database schema is behind this build (applied {applied}, expected {expected}); run the migrate command"
    )]
    Behind {
        /// Newest applied version (0 when none).
        applied: i64,
        /// Newest version the binary embeds.
        expected: i64,
    },
    /// The newest version is applied, but earlier embedded versions are not (a history filled out of order, or a
    /// row deleted by hand).
    #[error("the database lacks embedded migrations {versions:?}; run the migrate command")]
    Gap {
        /// Embedded versions that are not applied, ascending.
        versions: Vec<i64>,
    },
    /// The migrations table could not be read.
    #[error(transparent)]
    Db(#[from] DbError),
}

/// Applies the pending migrations (sqlx holds an advisory lock, so two runs cannot race).
///
/// # Errors
/// A migration fails or an applied one was edited.
pub async fn migrate(pool: &PgPool, migrator: &'static Migrator) -> Result<(), DbError> {
    migrator.run(pool).await?;
    Ok(())
}

/// Versions of the up migrations the binary embeds, ascending.
fn embedded_versions(migrator: &Migrator) -> Vec<i64> {
    let mut versions: Vec<i64> = migrator
        .iter()
        .filter(|m| m.migration_type.is_up_migration())
        .map(|m| m.version)
        .collect();
    versions.sort_unstable();
    versions.dedup();
    versions
}

/// The migrations table name when it is a plain identifier, optionally schema-qualified (ASCII letters, digits,
/// `_`, one `.` between parts, no part starting with a digit); anything else is a [`DbError::Config`].
fn checked_table_name(name: &str) -> Result<&str, DbError> {
    let plain = |part: &str| {
        part.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let parts: Vec<&str> = name.split('.').collect();
    if parts.len() <= 2 && parts.iter().all(|part| plain(part)) {
        Ok(name)
    } else {
        Err(DbError::Config(format!(
            "migrations table name {name:?} is not a plain identifier"
        )))
    }
}

/// The newest migration version this build embeds (0 for none).
#[must_use]
pub fn head_version(migrator: &'static Migrator) -> i64 {
    embedded_versions(migrator).last().copied().unwrap_or(0)
}

/// The decision of [`check_schema`] on plain lists: `embedded` versions of the binary, `applied` versions with
/// `success`, `failed` versions without. Order of checks: dirty, behind, gap.
///
/// # Errors
/// [`SchemaError::Dirty`], [`SchemaError::Behind`] or [`SchemaError::Gap`].
pub fn compare_versions(
    embedded: &[i64],
    applied: &[i64],
    failed: &[i64],
) -> Result<(), SchemaError> {
    if let Some(version) = failed.iter().min() {
        return Err(SchemaError::Dirty { version: *version });
    }
    let expected = embedded.iter().max().copied().unwrap_or(0);
    let newest = applied.iter().max().copied().unwrap_or(0);
    if newest < expected {
        return Err(SchemaError::Behind {
            applied: newest,
            expected,
        });
    }
    let mut versions: Vec<i64> = embedded
        .iter()
        .copied()
        .filter(|v| !applied.contains(v))
        .collect();
    versions.sort_unstable();
    versions.dedup();
    if versions.is_empty() {
        Ok(())
    } else {
        Err(SchemaError::Gap { versions })
    }
}

/// Read-only check that the database holds this build's migrations, by version, not by count: the migrations table
/// exists, no row is failed, the newest applied version reaches the head, and every embedded version is applied.
/// A database that is ahead of the binary (a rolling deploy) passes.
///
/// # Errors
/// [`SchemaError::Missing`], [`SchemaError::Dirty`], [`SchemaError::Behind`], [`SchemaError::Gap`], or
/// [`SchemaError::Db`] when the table cannot be read.
pub async fn check_schema(pool: &PgPool, migrator: &'static Migrator) -> Result<(), SchemaError> {
    let table: &str = &migrator.table_name;
    let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(table)
        .fetch_one(pool)
        .await
        .map_err(DbError::from)?;
    if !exists {
        return Err(SchemaError::Missing);
    }
    // An identifier cannot be a bind parameter: the name is the migrator's own setting (sqlx builds the same
    // statements), and it is checked to be a plain, optionally schema-qualified identifier before it joins the SQL.
    let sql = ["SELECT version, success FROM ", checked_table_name(table)?].concat();
    let rows: Vec<(i64, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .fetch_all(pool)
        .await
        .map_err(DbError::from)?;
    let applied: Vec<i64> = rows.iter().filter(|(_, ok)| *ok).map(|(v, _)| *v).collect();
    let failed: Vec<i64> = rows
        .iter()
        .filter(|(_, ok)| !*ok)
        .map(|(v, _)| *v)
        .collect();
    compare_versions(&embedded_versions(migrator), &applied, &failed)
}

/// Whether the database answers `SELECT 1` within `limit`; for a readiness probe (`keel::health::Check::new("database", is_up(..).await)`).
pub async fn is_up(pool: &PgPool, limit: Duration) -> bool {
    matches!(
        tokio::time::timeout(limit, sqlx::query("SELECT 1").execute(pool)).await,
        Ok(Ok(_))
    )
}

#[cfg(test)]
mod tests {
    use super::checked_table_name;

    #[test]
    fn a_plain_or_schema_qualified_table_name_passes() {
        for name in ["_sqlx_migrations", "app.schema_migrations", "T1"] {
            assert_eq!(checked_table_name(name).unwrap(), name);
        }
    }

    #[test]
    fn a_table_name_that_could_change_the_sql_is_refused() {
        for name in [
            "",
            "a.b.c",
            ".x",
            "x.",
            "1table",
            "x; DROP TABLE users",
            "\"quoted\"",
            "x--",
            "tablé",
        ] {
            assert!(checked_table_name(name).is_err(), "{name:?} passed");
        }
    }
}
