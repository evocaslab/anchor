//! Tests against a real PostgreSQL. They run when `ANCHOR_TEST_DATABASE_URL` names a server where the role may
//! `CREATE DATABASE` (`scripts/quality/with-postgres.sh` starts a throwaway one); otherwise each prints a skip line.

use std::time::Duration;

use anchor::testing::{TestDb, admin_url_from_env};
use anchor::{DbError, PoolConfig, SchemaError};
use sqlx::migrate::Migrator;

static MIGRATOR: Migrator = sqlx::migrate!("./tests/migrations");
static PREFIXED: Migrator = sqlx::migrate!("./tests/migrations_prefixed");
const ENV: &str = "ANCHOR_TEST_DATABASE_URL";

/// The admin URL, or `None` after saying why the test does nothing.
fn admin() -> Option<String> {
    if let Ok(url) = admin_url_from_env(ENV) {
        Some(url)
    } else {
        // CI must not skip silently: the gate sets the variable through with-postgres.sh.
        assert!(std::env::var_os("CI").is_none(), "{ENV} must be set in CI");
        eprintln!("SKIPPED: {ENV} is not set, the database tests did nothing");
        None
    }
}

#[tokio::test]
async fn a_migrated_database_passes_the_schema_check_and_answers() {
    let Some(url) = admin() else { return };
    let db = TestDb::migrated(&url, &MIGRATOR).await.unwrap();
    assert_eq!(anchor::head_version(&MIGRATOR), 3);
    anchor::check_schema(&db.pool, &MIGRATOR).await.unwrap();
    assert!(anchor::is_up(&db.pool, Duration::from_secs(2)).await);
    let zone: String = sqlx::query_scalar("SHOW TimeZone")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(zone, "UTC");
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn an_unmigrated_database_is_missing() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    assert!(matches!(
        anchor::check_schema(&db.pool, &MIGRATOR).await,
        Err(SchemaError::Missing)
    ));
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_missing_head_row_is_behind_a_deleted_middle_row_is_a_gap_a_failed_row_is_dirty() {
    let Some(url) = admin() else { return };
    let db = TestDb::migrated(&url, &MIGRATOR).await.unwrap();

    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 2")
        .execute(&db.pool)
        .await
        .unwrap();
    let Err(SchemaError::Gap { versions }) = anchor::check_schema(&db.pool, &MIGRATOR).await else {
        panic!("expected Gap");
    };
    assert_eq!(versions, vec![2]);

    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 3")
        .execute(&db.pool)
        .await
        .unwrap();
    assert!(matches!(
        anchor::check_schema(&db.pool, &MIGRATOR).await,
        Err(SchemaError::Behind {
            applied: 1,
            expected: 3
        })
    ));

    sqlx::query("UPDATE _sqlx_migrations SET success = false WHERE version = 1")
        .execute(&db.pool)
        .await
        .unwrap();
    assert!(matches!(
        anchor::check_schema(&db.pool, &MIGRATOR).await,
        Err(SchemaError::Dirty { version: 1 })
    ));
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn migrating_twice_is_harmless_and_a_transaction_rolls_back_unless_committed() {
    let Some(url) = admin() else { return };
    let db = TestDb::migrated(&url, &MIGRATOR).await.unwrap();
    anchor::migrate(&db.pool, &MIGRATOR).await.unwrap();

    let mut tx = anchor::begin(&db.pool).await.unwrap();
    sqlx::query("INSERT INTO notes (body) VALUES ('x')")
        .execute(&mut *tx)
        .await
        .unwrap();
    drop(tx);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);

    let mut tx = anchor::begin(&db.pool).await.unwrap();
    sqlx::query("INSERT INTO notes (body) VALUES ('x')")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_real_unique_violation_is_recognized_by_its_constraint() {
    let Some(url) = admin() else { return };
    let db = TestDb::migrated(&url, &MIGRATOR).await.unwrap();
    sqlx::query("INSERT INTO users (email) VALUES ('a@example.com')")
        .execute(&db.pool)
        .await
        .unwrap();
    let error: DbError = sqlx::query("INSERT INTO users (email) VALUES ('a@example.com')")
        .execute(&db.pool)
        .await
        .unwrap_err()
        .into();
    assert!(error.is_unique_violation("users_email_key"));
    assert!(!error.is_unique_violation("other_key"));
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_clone_of_a_template_has_its_schema_and_no_rows_of_other_tests() {
    let Some(url) = admin() else { return };
    let template = TestDb::migrated(&url, &MIGRATOR).await.unwrap();
    // The clone needs the template free of other sessions.
    template.pool.close().await;
    let clone = TestDb::from_template(&url, template.name()).await.unwrap();
    anchor::check_schema(&clone.pool, &MIGRATOR).await.unwrap();
    sqlx::query("INSERT INTO notes (body) VALUES ('only here')")
        .execute(&clone.pool)
        .await
        .unwrap();
    let other = TestDb::from_template(&url, template.name()).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(&other.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    other.cleanup().await.unwrap();
    clone.cleanup().await.unwrap();
    template.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_url_query_survives_and_cleanup_and_drop_remove_the_database() {
    let Some(url) = admin() else { return };
    let with_query = format!(
        "{url}{}application_name=anchor_test",
        if url.contains('?') { '&' } else { '?' }
    );
    let db = TestDb::empty(&with_query).await.unwrap();
    assert!(db.url.contains("application_name=anchor_test"));
    let name = db.name().to_owned();
    let app: String = sqlx::query_scalar("SHOW application_name")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(app, "anchor_test");
    drop(db);

    let admin_db = TestDb::empty(&url).await.unwrap();
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(&name)
            .fetch_one(&admin_db.pool)
            .await
            .unwrap();
    assert!(!exists, "Drop left {name} behind");
    admin_db.cleanup().await.unwrap();
}

#[tokio::test]
async fn a_pool_with_session_timeouts_sets_them_on_every_connection() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    let config = PoolConfig::new(2, Duration::from_secs(5))
        .with_session_timeouts(Duration::from_secs(30), Duration::from_mins(1));
    let pool = anchor::connect(&db.url, &config).await.unwrap();
    let statement: String = sqlx::query_scalar("SHOW statement_timeout")
        .fetch_one(&pool)
        .await
        .unwrap();
    let idle: String = sqlx::query_scalar("SHOW idle_in_transaction_session_timeout")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((statement.as_str(), idle.as_str()), ("30s", "1min"));
    pool.close().await;
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn schema_check_matches_a_file_name_prefix_in_a_real_history() {
    let Some(url) = admin() else { return };
    // sqlx records `0100_billing_init.sql` as `billing init`; `0101_billingXother.sql` must not match `billing_`.
    let db = TestDb::migrated(&url, &PREFIXED).await.unwrap();

    let status = anchor::schema_check(&db.pool, "billing_", 100, 100)
        .await
        .unwrap();
    assert!(status.ok, "unexpected status: {status:?}");
    assert_eq!(status.applied, 100);
    assert_eq!(status.dirty, None);

    let missing = anchor::schema_check(&db.pool, "missing_", 1, 10)
        .await
        .unwrap();
    assert!(!missing.ok);
    assert_eq!(missing.applied, 0);

    sqlx::query("UPDATE _sqlx_migrations SET success = false WHERE version = 100")
        .execute(&db.pool)
        .await
        .unwrap();
    let dirty = anchor::schema_check(&db.pool, "billing_", 100, 100)
        .await
        .unwrap();
    assert!(!dirty.ok);
    assert_eq!(dirty.dirty, Some(100));
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn schema_dump_is_deterministic_and_upgrade_macro_matches_snapshot() {
    let Some(url) = admin() else { return };
    let db = TestDb::migrated(&url, &MIGRATOR).await.unwrap();
    let first = anchor::schema_dump(&db.pool, "public").await.unwrap();
    let second = anchor::schema_dump(&db.pool, "public").await.unwrap();
    assert_eq!(first, second);
    assert!(first.contains("notes.body"), "dump: {first}");
    assert!(first.contains("users.email"), "dump: {first}");
    assert!(!first.contains("_sqlx_migrations"), "dump: {first}");
    db.cleanup().await.unwrap();

    // "Tag N" held only the first migration.
    let tag_dir = std::env::temp_dir().join(format!("anchor_tag_migs_{}", std::process::id()));
    std::fs::create_dir_all(&tag_dir).unwrap();
    std::fs::copy(
        "tests/migrations/0001_users.sql",
        tag_dir.join("0001_users.sql"),
    )
    .unwrap();
    anchor::assert_upgrade_matches_snapshot!(&url, &tag_dir, &MIGRATOR, "public", &first);
    let _ = std::fs::remove_dir_all(&tag_dir);
}
