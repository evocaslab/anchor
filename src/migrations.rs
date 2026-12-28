//! Applying migrations and checking that a database matches the binary.
//!
//! The consumer embeds its migrations (`static MIGRATOR: Migrator = sqlx::migrate!("./migrations")`) and passes
//! that `&'static Migrator` to every function here. Only the release step calls [`migrate`]; the server calls
//! [`check_schema`] at start and refuses to run on a database that is not at its head
//! (the org's `db-migrations` practice).

use std::collections::BTreeSet;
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

/// Status of a prefixed migration history reported by [`schema_check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaStatus {
    /// Migration description prefix that was checked.
    pub prefix: String,
    /// Newest successfully applied version matching `prefix` (`0` when none).
    pub applied: i64,
    /// Lowest version this build can run against.
    pub expected_min: i64,
    /// Highest version this build knows about.
    pub known_max: i64,
    /// Whether `applied` satisfies `expected_min <= applied <= known_max` with no failed rows.
    pub ok: bool,
    /// Lowest failed migration version matching `prefix`, if any.
    pub dirty: Option<i64>,
}

/// The `LIKE` pattern of the descriptions whose file name starts with `prefix`: sqlx records a file's name with every
/// `_` as a space, so the prefix is read the same way; the wildcards `\` and `%` are escaped.
fn description_pattern(prefix: &str) -> String {
    let mut pattern = String::with_capacity(prefix.len() + 1);
    for ch in prefix.replace('_', " ").chars() {
        if matches!(ch, '\\' | '%') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

/// Evaluates [`schema_check`] on plain lists of versions matching `prefix`: `applied` versions with `success`,
/// `failed` versions without.
#[must_use]
pub fn evaluate_prefixed_versions(
    prefix: &str,
    expected_min: i64,
    known_max: i64,
    applied: &[i64],
    failed: &[i64],
) -> SchemaStatus {
    let dirty = failed.iter().min().copied();
    let newest = applied.iter().max().copied().unwrap_or(0);
    let ok = dirty.is_none() && newest >= expected_min && newest <= known_max;
    SchemaStatus {
        prefix: prefix.to_owned(),
        applied: newest,
        expected_min,
        known_max,
        ok,
        dirty,
    }
}

/// Read-only check of a library's prefixed migration history inside `_sqlx_migrations`.
///
/// `prefix` is the start of the migration's name as the file spells it (`billing_` for `0100_billing_init.sql`,
/// which sqlx records as `billing init`; `_` and a space are therefore the same). The check then
/// reports the newest applied version and whether it lies in `expected_min..=known_max` with no failed row.
/// Intended for a service's readiness response body, one entry per library.
///
/// # Errors
/// [`DbError`] when the database query fails.
pub async fn schema_check(
    pool: &PgPool,
    prefix: &str,
    expected_min: i64,
    known_max: i64,
) -> Result<SchemaStatus, DbError> {
    let exists: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(pool)
        .await?;
    if !exists {
        return Ok(evaluate_prefixed_versions(
            prefix,
            expected_min,
            known_max,
            &[],
            &[],
        ));
    }
    let rows: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT version, success FROM _sqlx_migrations WHERE description LIKE $1 ESCAPE '\\'",
    )
    .bind(description_pattern(prefix))
    .fetch_all(pool)
    .await?;
    let applied: Vec<i64> = rows.iter().filter(|(_, ok)| *ok).map(|(v, _)| *v).collect();
    let failed: Vec<i64> = rows
        .iter()
        .filter(|(_, ok)| !*ok)
        .map(|(v, _)| *v)
        .collect();
    Ok(evaluate_prefixed_versions(
        prefix,
        expected_min,
        known_max,
        &applied,
        &failed,
    ))
}

/// Returns a deterministic plain-text snapshot of the columns in `schema`, excluding `_sqlx_migrations`.
///
/// Each line has the form `<table>.<column> <data_type> <nullable|not_null>`, sorted by table and column name.
///
/// # Errors
/// [`DbError`] when querying `information_schema.columns` fails.
pub async fn schema_dump(pool: &PgPool, schema: &str) -> Result<String, DbError> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT table_name::text, column_name::text, data_type::text, is_nullable::text \
         FROM information_schema.columns \
         WHERE table_schema = $1 AND table_name <> '_sqlx_migrations' \
         ORDER BY table_name, column_name",
    )
    .bind(schema)
    .fetch_all(pool)
    .await?;
    let mut lines = Vec::with_capacity(rows.len());
    for (table, column, data_type, is_nullable) in rows {
        let nullability = if is_nullable == "YES" {
            "nullable"
        } else {
            "not_null"
        };
        lines.push(format!("{table}.{column} {data_type} {nullability}"));
    }
    Ok(lines.join("\n"))
}

/// Returns the `table.column` identifiers present in `previous` that are missing from `head`, sorted and
/// deduplicated.
///
/// Reads the line format emitted by [`schema_dump`] (`<table>.<column> <type> <nullability>`); blank lines and
/// `#` comments are ignored. Use this in a contract-step test to verify a minor release keeps every column the
/// previous release's code reads.
#[must_use]
pub fn missing_columns(previous: &str, head: &str) -> Vec<String> {
    let parse_cols = |dump: &str| -> BTreeSet<String> {
        dump.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .filter_map(|line| line.split_whitespace().next())
            .map(str::to_owned)
            .collect()
    };
    let needed = parse_cols(previous);
    let available = parse_cols(head);
    needed.difference(&available).cloned().collect()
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
    use super::{checked_table_name, description_pattern};

    #[test]
    fn a_description_pattern_reads_underscores_as_sqlx_does_and_escapes_wildcards() {
        assert_eq!(description_pattern("billing_"), "billing %");
        assert_eq!(description_pattern("a%b\\c"), "a\\%b\\\\c%");
        assert_eq!(description_pattern(""), "%");
    }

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
