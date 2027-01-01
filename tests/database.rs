//! Tests against a real PostgreSQL. They run when `ANCHOR_TEST_DATABASE_URL` names a server where the role may
//! `CREATE DATABASE` (`scripts/quality/with-postgres.sh` starts a throwaway one); otherwise each prints a skip line.

use std::time::Duration;

use anchor::testing::{
    ForeignKeyException, TestDb, TestDbError, admin_url_from_env, assert_foreign_keys_indexed,
    assert_same_query_count, assert_time_limits, assert_uses_index,
};
use anchor::{DbError, PoolConfig, SchemaError};
use sqlx::PgPool;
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

/// The name goes into the SQL text, so an existing table with an odd name is refused before that.
#[tokio::test]
async fn a_migrations_table_with_a_name_that_is_not_plain_is_refused() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    sqlx::raw_sql(r#"CREATE TABLE "bad-name" (version bigint, success boolean)"#)
        .execute(&db.pool)
        .await
        .unwrap();
    let mut migrator = sqlx::migrate!("./tests/migrations");
    migrator.dangerous_set_table_name(r#""bad-name""#);
    assert!(matches!(
        anchor::check_schema(&db.pool, Box::leak(Box::new(migrator))).await,
        Err(SchemaError::Db(DbError::Config(_)))
    ));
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
async fn a_migrations_table_without_the_columns_is_a_database_error() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    sqlx::raw_sql("CREATE TABLE _sqlx_migrations (x int)")
        .execute(&db.pool)
        .await
        .unwrap();
    assert!(matches!(
        anchor::check_schema(&db.pool, &MIGRATOR).await,
        Err(SchemaError::Db(DbError::Sqlx(_)))
    ));
    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn upgrade_and_dump_fails_on_a_missing_dir() {
    let Some(url) = admin() else { return };
    let dir = std::path::Path::new("/nonexistent/anchor-migrations");
    let dumped = anchor::testing::upgrade_and_dump(&url, dir, &MIGRATOR, "public").await;
    assert!(
        matches!(dumped, Err(TestDbError::Db(DbError::Migrate(_)))),
        "{dumped:?}"
    );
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
async fn migrate_returns_migrate_error_when_sql_fails() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    sqlx::query("CREATE TABLE users (id int)")
        .execute(&db.pool)
        .await
        .unwrap();
    let result = anchor::migrate(&db.pool, &MIGRATOR).await;
    assert!(matches!(result, Err(DbError::Migrate(_))));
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
async fn a_clone_of_a_missing_template_is_a_database_error() {
    let Some(url) = admin() else { return };
    let cloned = TestDb::from_template(&url, "anchor_missing_template_db").await;
    assert!(matches!(cloned, Err(TestDbError::Db(DbError::Sqlx(_)))));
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

fn panic_message(err: tokio::task::JoinError) -> String {
    let payload = err.into_panic();
    if let Some(msg) = payload.downcast_ref::<String>() {
        msg.clone()
    } else if let Some(msg) = payload.downcast_ref::<&str>() {
        (*msg).to_owned()
    } else {
        String::new()
    }
}

async fn seed_accounts_and_entries(pool: &PgPool, count: usize) {
    sqlx::query("TRUNCATE entries, accounts RESTART IDENTITY")
        .execute(pool)
        .await
        .unwrap();
    let count_i64 = i64::try_from(count).unwrap();
    sqlx::query(
        "INSERT INTO accounts (name)
         SELECT 'acct-' || g FROM generate_series(1, $1) AS g",
    )
    .bind(count_i64)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO entries (account_id, body)
         SELECT id, 'entry-' || id FROM accounts",
    )
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn assert_same_query_count_catches_n_plus_one_and_passes_on_a_join() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    sqlx::raw_sql(
        "CREATE TABLE accounts (id bigserial PRIMARY KEY, name text NOT NULL);
         CREATE TABLE entries (
             id bigserial PRIMARY KEY,
             account_id bigint NOT NULL REFERENCES accounts(id),
             body text NOT NULL
         );
         CREATE INDEX entries_account_id_idx ON entries (account_id);",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    // Planted bad case: 1 query for accounts + N queries for entries.
    let bad_pool = db.pool.clone();
    let failure = tokio::spawn(async move {
        assert_same_query_count(
            3,
            30,
            |n| {
                let pool = bad_pool.clone();
                async move {
                    seed_accounts_and_entries(&pool, n).await;
                }
            },
            |()| {
                let pool = bad_pool.clone();
                async move {
                    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM accounts ORDER BY id")
                        .fetch_all(&pool)
                        .await
                        .unwrap();
                    for id in ids {
                        let _: Vec<String> =
                            sqlx::query_scalar("SELECT body FROM entries WHERE account_id = $1")
                                .bind(id)
                                .fetch_all(&pool)
                                .await
                                .unwrap();
                    }
                }
            },
        )
        .await;
    })
    .await
    .expect_err("expected N+1 loop to fail assert_same_query_count");
    let message = panic_message(failure);
    assert!(message.contains("4 queries for 3 rows"), "{message}");
    assert!(message.contains("31 queries for 30 rows"), "{message}");
    assert!(
        message.contains("SELECT body FROM entries WHERE account_id = $1"),
        "{message}"
    );

    // Fixed case: a single JOIN serves 3 and 30 rows in 1 query each.
    let pool = &db.pool;
    assert_same_query_count(
        3,
        30,
        |n| async move { seed_accounts_and_entries(pool, n).await },
        |()| async move {
            let rows: Vec<(i64, String)> = sqlx::query_as(
                "SELECT a.id, e.body
                 FROM accounts a
                 JOIN entries e ON e.account_id = a.id
                 ORDER BY a.id",
            )
            .fetch_all(pool)
            .await
            .unwrap();
            assert_ne!(rows, [] as [(i64, std::string::String); 0]);
        },
    )
    .await;

    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn assert_foreign_keys_indexed_catches_missing_and_partial_indexes_and_passes_when_fixed() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    sqlx::raw_sql(
        "CREATE TABLE parents (id bigserial PRIMARY KEY);
         CREATE TABLE children (
             id bigserial PRIMARY KEY,
             parent_id bigint NOT NULL REFERENCES parents(id),
             active boolean NOT NULL DEFAULT true
         );",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    // Planted bad case: foreign key without an index.
    let pool = db.pool.clone();
    let failure = tokio::spawn(async move {
        assert_foreign_keys_indexed(&pool, &[]).await;
    })
    .await
    .expect_err("expected unindexed foreign key to fail");
    let message = panic_message(failure);
    assert!(message.contains("children_parent_id_fkey"), "{message}");
    assert!(message.contains("public.children"), "{message}");

    // A partial index does not cover the foreign key either.
    sqlx::query("CREATE INDEX children_partial_idx ON children (parent_id) WHERE active")
        .execute(&db.pool)
        .await
        .unwrap();
    let pool = db.pool.clone();
    let partial_failure = tokio::spawn(async move {
        assert_foreign_keys_indexed(&pool, &[]).await;
    })
    .await
    .expect_err("expected partial index not to satisfy foreign key check");
    let partial_msg = panic_message(partial_failure);
    assert!(partial_msg.contains("children_parent_id_fkey"));

    // Named exception with a reason passes.
    let exception = ForeignKeyException::new("children_parent_id_fkey", "small archive table");
    assert_foreign_keys_indexed(&db.pool, &[exception]).await;

    // Fixed case: full covering index passes with no exceptions.
    sqlx::query("CREATE INDEX children_parent_id_idx ON children (parent_id)")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_foreign_keys_indexed(&db.pool, &[]).await;

    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn assert_time_limits_fails_when_disabled_and_passes_when_set() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();

    // Planted bad case: default PoolConfig leaves both PostgreSQL limits at 0.
    let unlimited = anchor::connect(&db.url, &PoolConfig::new(2, Duration::from_secs(5)))
        .await
        .unwrap();
    let check_pool = unlimited.clone();
    let failure = tokio::spawn(async move {
        assert_time_limits(&check_pool).await;
    })
    .await
    .expect_err("expected zero session timeouts to fail");
    let message = panic_message(failure);
    assert!(message.contains("statement_timeout"), "{message}");
    assert!(
        message.contains("idle_in_transaction_session_timeout"),
        "{message}"
    );
    unlimited.close().await;

    // Fixed case: both session timeouts configured.
    let limited_config = PoolConfig::new(2, Duration::from_secs(5))
        .with_session_timeouts(Duration::from_secs(30), Duration::from_mins(1));
    let limited = anchor::connect(&db.url, &limited_config).await.unwrap();
    assert_time_limits(&limited).await;
    limited.close().await;

    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn assert_uses_index_catches_seq_scan_and_passes_with_index() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    sqlx::raw_sql(
        "CREATE TABLE statuses (id int PRIMARY KEY, label text NOT NULL);
         INSERT INTO statuses (id, label) VALUES (1, 'open'), (2, 'closed'), (3, 'archived');
         CREATE TABLE items (
             id bigserial PRIMARY KEY,
             status_id int NOT NULL REFERENCES statuses(id),
             code text NOT NULL
         );
         CREATE INDEX items_status_id_idx ON items (status_id);
         INSERT INTO items (status_id, code)
         SELECT ((g - 1) % 3) + 1, 'item-' || g
         FROM generate_series(1, 2000) AS g;",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    // Planted bad case: big table queried on unindexed `code`.
    let pool = db.pool.clone();
    let failure = tokio::spawn(async move {
        assert_uses_index(&pool, "SELECT id FROM items WHERE code = 'item-500'").await;
    })
    .await
    .expect_err("expected unindexed big-table query to fail");
    let message = panic_message(failure);
    assert!(message.contains("Seq Scan"), "{message}");
    assert!(message.contains("items"), "{message}");

    // Fixed case: add the index, then both a point lookup and a join with the tiny lookup table pass.
    sqlx::query("CREATE INDEX items_code_idx ON items (code)")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_uses_index(&db.pool, "SELECT id FROM items WHERE code = 'item-500'").await;
    assert_uses_index(
        &db.pool,
        "SELECT i.id, s.label FROM items i JOIN statuses s ON s.id = i.status_id WHERE i.code = 'item-500'",
    )
    .await;

    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn assert_uses_index_refuses_empty_sql_and_sql_that_cannot_be_explained() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();

    for (sql, expected) in [
        ("  ;", "SQL is empty"),
        ("SELECT id FROM nonexistent_table", "EXPLAIN failed"),
    ] {
        let pool = db.pool.clone();
        let failure = tokio::spawn(async move {
            assert_uses_index(&pool, sql).await;
        })
        .await
        .expect_err("expected the SQL to be refused");
        let message = panic_message(failure);
        assert!(message.contains(expected), "{message}");
    }

    db.cleanup().await.unwrap();
}

#[tokio::test]
async fn assert_uses_index_judges_the_scanned_table_not_a_namesake_on_the_search_path() {
    let Some(url) = admin() else { return };
    let db = TestDb::empty(&url).await.unwrap();
    // `public.items` is tiny, `archive.items` is big and has no index on `code`.
    sqlx::raw_sql(
        "CREATE TABLE items (id int PRIMARY KEY, code text NOT NULL);
         INSERT INTO items VALUES (1, 'item-1');
         CREATE SCHEMA archive;
         CREATE TABLE archive.items (id int PRIMARY KEY, code text NOT NULL);
         INSERT INTO archive.items SELECT g, 'item-' || g FROM generate_series(1, 2000) AS g;",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    // The first branch gives the plan its index scan, so only the row count can fail it.
    let pool = db.pool.clone();
    let failure = tokio::spawn(async move {
        assert_uses_index(
            &pool,
            "SELECT id FROM archive.items WHERE id = 7
             UNION ALL SELECT id FROM archive.items WHERE code = 'item-500'",
        )
        .await;
    })
    .await
    .expect_err("expected the unindexed scan of archive.items to fail");
    let message = panic_message(failure);
    assert!(
        message.contains("sequential scan on big table `archive.items`"),
        "{message}"
    );

    db.cleanup().await.unwrap();
}
