//! Built-in practice tests: what every consumer gets by upgrading (HQ practices/shared-libraries.md, rule 8).
//! Pure logic only; the tests that need a server are in `tests/database.rs`.

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt;
use std::time::Duration;

use anchor::migrations::{compare_versions, evaluate_prefixed_versions, missing_columns};
use anchor::pool::{DEFAULT_IDLE_TIMEOUT, DEFAULT_MAX_LIFETIME, normalize_url};
use anchor::testing::{
    BIG_TABLE_ROWS, ForeignKeyException, SessionTimeLimits, UnindexedForeignKey,
    check_plan_uses_index, check_query_counts, check_time_limits, check_unindexed_foreign_keys,
    parse_explain_plan, quote_ident, retry, with_database,
};
use anchor::{DbError, PoolConfig, SchemaError, connect_options};
use sqlx::error::{DatabaseError, ErrorKind};

// URL

#[test]
fn a_python_driver_suffix_is_dropped() {
    for (given, want) in [
        (
            "postgresql+psycopg://u:p@h:5432/db",
            "postgresql://u:p@h:5432/db",
        ),
        (
            "postgres+asyncpg://h/db?sslmode=disable",
            "postgres://h/db?sslmode=disable",
        ),
        ("  postgresql://h/db \n", "postgresql://h/db"),
        ("postgres://h/db", "postgres://h/db"),
    ] {
        assert_eq!(normalize_url(given).unwrap(), want);
    }
}

#[test]
fn a_url_that_is_not_postgres_fails_loudly() {
    for bad in [
        "sqlite:///x.db",
        "mysql://h/db",
        "postgresqlx://h/db",
        "h/db",
        "",
        "postgresql+://h/db",
    ] {
        assert!(
            matches!(normalize_url(bad), Err(DbError::Config(_))),
            "{bad}"
        );
    }
}

#[test]
fn connections_are_forced_to_utc() {
    let options = connect_options("postgresql+psycopg://u@h/db").unwrap();
    assert_eq!(options.get_database(), Some("db"));
    assert_eq!(options.get_options(), Some("-c TimeZone=UTC"));
}

#[test]
fn a_malformed_postgres_url_fails_to_parse() {
    let err = connect_options("postgresql://user@host:notaport/db");
    assert!(matches!(err, Err(DbError::Sqlx(_))));
}

// no schema (ARCHITECTURE.md, Invariants)

#[test]
fn anchor_owns_no_schema() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        !root.join("migrations").exists(),
        "anchor ships no migrations"
    );
    for entry in std::fs::read_dir(root.join("src")).unwrap() {
        let source = std::fs::read_to_string(entry.unwrap().path())
            .unwrap()
            .to_uppercase();
        for ddl in ["CREATE TABLE", "ALTER TABLE", "CREATE INDEX"] {
            assert!(!source.contains(ddl), "DDL in src: {ddl}");
        }
    }
}

/// The one SQL file anchor ships is a template the consumer copies: only the queue's tables, all prefixed.
#[test]
fn the_job_tables_are_a_prefixed_template_for_the_consumer() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files: Vec<_> = std::fs::read_dir(root.join("sql"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(files, ["jobs.sql"]);
    let tables: Vec<&str> = anchor::jobs::SCHEMA_SQL
        .lines()
        .filter_map(|line| line.strip_prefix("CREATE TABLE "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();
    assert_eq!(tables, ["anchor_jobs", "anchor_worker_heartbeats"]);
}

// job retries (HQ jobs-and-integrations, rule 2: exponential backoff with full jitter and a cap)

#[test]
fn retries_double_up_to_a_cap_and_are_jittered() {
    let ceilings: Vec<u64> = [1, 2, 3, 10, 11, 30]
        .into_iter()
        .map(|attempts| {
            let fixed = anchor::jobs::Backoff {
                draw: || 1.0,
                ..anchor::jobs::Backoff::default()
            };
            fixed.delay(attempts).as_secs()
        })
        .collect();
    assert_eq!(ceilings, [5, 10, 20, 2560, 3600, 3600]);
    let half = anchor::jobs::Backoff {
        draw: || 0.5,
        ..anchor::jobs::Backoff::default()
    };
    assert_eq!(half.delay(3), Duration::from_secs(10));
}

// pool config

#[test]
fn a_pool_config_states_every_value() {
    let config = PoolConfig::new(8, Duration::from_secs(5));
    assert_eq!(config.max_connections, 8);
    assert_eq!(config.min_connections, 0);
    assert_eq!(config.acquire_timeout, Duration::from_secs(5));
    assert_eq!(config.idle_timeout, Some(DEFAULT_IDLE_TIMEOUT));
    assert_eq!(config.max_lifetime, Some(DEFAULT_MAX_LIFETIME));
    assert_eq!(config.statement_timeout, None);
    assert_eq!(config.idle_in_transaction_timeout, None);
}

#[test]
fn session_timeouts_become_millisecond_startup_options_after_utc() {
    let plain = PoolConfig::new(2, Duration::from_secs(5));
    assert_eq!(
        plain
            .connect_options("postgresql://u@h/db")
            .unwrap()
            .get_options(),
        Some("-c TimeZone=UTC")
    );
    let limited = plain.with_session_timeouts(Duration::from_secs(30), Duration::from_mins(1));
    assert_eq!(limited.statement_timeout, Some(Duration::from_secs(30)));
    assert_eq!(
        limited
            .connect_options("postgresql://u@h/db")
            .unwrap()
            .get_options(),
        Some(
            "-c TimeZone=UTC -c statement_timeout=30000 -c idle_in_transaction_session_timeout=60000"
        )
    );
    let off = plain.with_session_timeouts(Duration::ZERO, Duration::ZERO);
    assert_eq!(
        off.connect_options("postgresql://u@h/db")
            .unwrap()
            .get_options(),
        Some("-c TimeZone=UTC -c statement_timeout=0 -c idle_in_transaction_session_timeout=0")
    );
}

#[tokio::test]
async fn a_lazy_pool_does_not_touch_the_server() {
    let pool = anchor::connect_lazy(
        "postgresql://u@127.0.0.1:1/db",
        &PoolConfig::new(2, Duration::from_millis(200)),
    )
    .unwrap();
    assert_eq!(pool.size(), 0);
    assert!(!anchor::is_up(&pool, Duration::from_millis(300)).await);
}

// schema versions

#[test]
fn a_database_at_the_head_passes() {
    assert!(compare_versions(&[1, 2, 3], &[1, 2, 3], &[]).is_ok());
    assert!(compare_versions(&[], &[], &[]).is_ok());
}

#[test]
fn a_database_ahead_of_the_binary_passes() {
    assert!(compare_versions(&[1, 2], &[1, 2, 3], &[]).is_ok());
}

#[test]
fn a_database_behind_the_head_says_both_versions() {
    let Err(SchemaError::Behind { applied, expected }) = compare_versions(&[1, 2, 3], &[1, 2], &[])
    else {
        panic!("expected Behind");
    };
    assert_eq!((applied, expected), (2, 3));
    assert!(matches!(
        compare_versions(&[1], &[], &[]),
        Err(SchemaError::Behind {
            applied: 0,
            expected: 1
        })
    ));
}

#[test]
fn a_gap_filled_history_is_found_even_when_the_count_matches() {
    // Three embedded versions, three rows applied, but version 2 is missing and an unknown 9 sits there: a count
    // check passes, the version check does not.
    let Err(SchemaError::Gap { versions }) = compare_versions(&[1, 2, 3], &[1, 3, 9], &[]) else {
        panic!("expected Gap");
    };
    assert_eq!(versions, vec![2]);
}

#[test]
fn a_failed_row_is_dirty_before_anything_else() {
    assert!(matches!(
        compare_versions(&[1, 2, 3], &[1], &[3, 2]),
        Err(SchemaError::Dirty { version: 2 })
    ));
}

#[test]
fn prefixed_schema_check_reports_window_and_dirty_state() {
    let ok = evaluate_prefixed_versions("billing_", 2, 4, &[1, 2, 3], &[]);
    assert!(ok.ok);
    assert_eq!(ok.prefix, "billing_");
    assert_eq!(ok.applied, 3);
    assert_eq!(ok.dirty, None);

    let behind = evaluate_prefixed_versions("billing_", 2, 4, &[1], &[]);
    assert!(!behind.ok);
    assert_eq!(behind.applied, 1);

    let ahead = evaluate_prefixed_versions("billing_", 2, 4, &[1, 5], &[]);
    assert!(!ahead.ok);
    assert_eq!(ahead.applied, 5);

    let dirty = evaluate_prefixed_versions("billing_", 1, 4, &[1, 2], &[4, 2]);
    assert!(!dirty.ok);
    assert_eq!(dirty.dirty, Some(2));

    let empty = evaluate_prefixed_versions("billing_", 1, 4, &[], &[]);
    assert!(!empty.ok);
    assert_eq!(empty.applied, 0);
}

#[test]
fn contract_check_finds_columns_dropped_from_head() {
    let previous = "\
# columns read by previous release
users.id bigint not_null
users.email text not_null

notes.body text nullable
";
    let expanded = "\
notes.body text nullable
notes.title text nullable
users.email text not_null
users.id bigint not_null
";
    assert_eq!(missing_columns(previous, expanded), [] as [String; 0]);

    let broken = "\
notes.body text nullable
users.id bigint not_null
";
    assert_eq!(missing_columns(previous, broken), vec!["users.email"]);
}

// errors

#[derive(Debug)]
struct Fake {
    kind: ErrorKind,
    constraint: Option<&'static str>,
}

impl fmt::Display for Fake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("fake database error")
    }
}

impl std::error::Error for Fake {}

impl DatabaseError for Fake {
    fn message(&self) -> &'static str {
        "fake database error"
    }
    fn code(&self) -> Option<Cow<'_, str>> {
        None
    }
    fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        self
    }
    fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
        self
    }
    fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
        self
    }
    fn constraint(&self) -> Option<&str> {
        self.constraint
    }
    fn kind(&self) -> ErrorKind {
        match self.kind {
            ErrorKind::UniqueViolation => ErrorKind::UniqueViolation,
            _ => ErrorKind::Other,
        }
    }
}

fn database_error(kind: ErrorKind, constraint: Option<&'static str>) -> DbError {
    sqlx::Error::Database(Box::new(Fake { kind, constraint })).into()
}

#[test]
fn a_unique_violation_is_matched_by_constraint_name() {
    let error = database_error(ErrorKind::UniqueViolation, Some("users_email_key"));
    assert!(error.is_unique_violation("users_email_key"));
    assert!(!error.is_unique_violation("users_name_key"));
    assert!(error.is_any_unique_violation());
}

#[test]
fn other_errors_are_not_unique_violations() {
    assert!(
        !database_error(ErrorKind::Other, Some("users_email_key"))
            .is_unique_violation("users_email_key")
    );
    assert!(!DbError::from(sqlx::Error::PoolTimedOut).is_unique_violation("x"));
    assert!(!DbError::Config("x".to_owned()).is_any_unique_violation());
}

#[test]
fn sqlx_errors_convert_with_question_mark() {
    fn fails() -> Result<(), DbError> {
        Err(sqlx::Error::RowNotFound)?
    }
    assert!(matches!(
        fails(),
        Err(DbError::Sqlx(sqlx::Error::RowNotFound))
    ));
}

// test database helpers

#[test]
fn the_database_name_is_replaced_and_the_query_kept() {
    for (url, want) in [
        (
            "postgres://u:p@h:5432/postgres",
            "postgres://u:p@h:5432/new",
        ),
        (
            "postgres://u:p@h:5432/postgres?sslmode=disable&x=1",
            "postgres://u:p@h:5432/new?sslmode=disable&x=1",
        ),
        ("postgres://u@h", "postgres://u@h/new"),
        (
            "postgres://u@h?sslmode=disable",
            "postgres://u@h/new?sslmode=disable",
        ),
    ] {
        assert_eq!(with_database(url, "new"), want);
    }
}

#[test]
fn identifiers_are_quoted() {
    assert_eq!(quote_ident("tpl"), "\"tpl\"");
    assert_eq!(quote_ident("a\"; DROP"), "\"a\"\"; DROP\"");
}

#[tokio::test]
async fn retry_stops_at_the_first_success_and_at_the_attempt_limit() {
    let calls = Cell::new(0_u32);
    let ok: Result<u32, &str> = retry(5, Duration::from_millis(1), || {
        calls.set(calls.get() + 1);
        let n = calls.get();
        async move { if n < 3 { Err("not yet") } else { Ok(n) } }
    })
    .await;
    assert_eq!(ok, Ok(3));

    let calls = Cell::new(0_u32);
    let failed: Result<(), u32> = retry(4, Duration::from_millis(1), || {
        calls.set(calls.get() + 1);
        let n = calls.get();
        async move { Err(n) }
    })
    .await;
    assert_eq!(failed, Err(4));
}

// query performance test helpers

#[test]
fn query_count_check_passes_when_equal_and_prints_repeated_statement_on_growth() {
    let fixed = vec!["SELECT id, body FROM notes".to_owned()];
    assert!(check_query_counts(3, &fixed, 30, &fixed).is_ok());

    let empty: Vec<String> = Vec::new();
    let none = check_query_counts(3, &empty, 30, &empty).unwrap_err();
    assert!(none.contains("no sqlx::query events"), "{none}");

    let repeated = "SELECT body FROM notes WHERE user_id = $1";
    let mut small = vec!["SELECT id FROM users".to_owned()];
    small.extend(std::iter::repeat_n(repeated.to_owned(), 3));
    let mut large = vec!["SELECT id FROM users".to_owned()];
    large.extend(std::iter::repeat_n(repeated.to_owned(), 30));
    let err = check_query_counts(3, &small, 30, &large).unwrap_err();
    assert!(err.contains("4 queries for 3 rows"), "{err}");
    assert!(err.contains("31 queries for 30 rows"), "{err}");
    assert!(err.contains(&format!("3 -> 30: {repeated}")), "{err}");
}

#[test]
fn unindexed_foreign_keys_fail_unless_named_with_a_reason() {
    let unindexed = vec![UnindexedForeignKey {
        schema: "public".to_owned(),
        table: "notes".to_owned(),
        constraint: "notes_user_id_fkey".to_owned(),
        columns: vec!["user_id".to_owned()],
    }];
    assert!(check_unindexed_foreign_keys(&[], &[]).is_ok());

    let err = check_unindexed_foreign_keys(&unindexed, &[]).unwrap_err();
    assert!(err.contains("public.notes (user_id)"), "{err}");
    assert!(err.contains("notes_user_id_fkey"), "{err}");

    let no_reason = ForeignKeyException::new("notes_user_id_fkey", "   ");
    let err = check_unindexed_foreign_keys(&unindexed, &[no_reason]).unwrap_err();
    assert!(err.contains("needs a reason"), "{err}");

    let no_name = ForeignKeyException::new("", "tiny table");
    let err = check_unindexed_foreign_keys(&unindexed, &[no_name]).unwrap_err();
    assert!(err.contains("must name a constraint"), "{err}");

    let allowed = ForeignKeyException::new("notes_user_id_fkey", "write-only archive");
    assert!(check_unindexed_foreign_keys(&unindexed, &[allowed]).is_ok());
}

#[test]
fn an_exception_never_hides_a_foreign_key_of_the_same_name_elsewhere() {
    let in_schema = |schema: &str| UnindexedForeignKey {
        schema: schema.to_owned(),
        table: "notes".to_owned(),
        constraint: "notes_user_id_fkey".to_owned(),
        columns: vec!["user_id".to_owned()],
    };
    let unindexed = vec![in_schema("app"), in_schema("archive")];

    let bare = ForeignKeyException::new("notes_user_id_fkey", "write-only archive");
    let err = check_unindexed_foreign_keys(&unindexed, &[bare]).unwrap_err();
    assert!(err.contains("schema.table.constraint"), "{err}");

    let archive =
        ForeignKeyException::new("archive.notes.notes_user_id_fkey", "write-only archive");
    let err = check_unindexed_foreign_keys(&unindexed, &[archive]).unwrap_err();
    assert!(err.contains("app.notes (user_id)"), "{err}");
    assert!(!err.contains("archive.notes (user_id)"), "{err}");

    let app = ForeignKeyException::new("app.notes.notes_user_id_fkey", "three rows");
    assert!(check_unindexed_foreign_keys(&unindexed, &[archive, app]).is_ok());
}

#[test]
fn time_limits_check_requires_both_timeouts_to_be_non_zero() {
    let ok = SessionTimeLimits {
        statement_timeout: Duration::from_secs(30),
        idle_in_transaction_timeout: Duration::from_mins(1),
    };
    assert!(check_time_limits(ok).is_ok());

    let both_zero = check_time_limits(SessionTimeLimits {
        statement_timeout: Duration::ZERO,
        idle_in_transaction_timeout: Duration::ZERO,
    })
    .unwrap_err();
    assert!(both_zero.contains("statement_timeout is 0"), "{both_zero}");
    assert!(
        both_zero.contains("idle_in_transaction_session_timeout is 0"),
        "{both_zero}"
    );

    let one_zero = check_time_limits(SessionTimeLimits {
        statement_timeout: Duration::from_secs(10),
        idle_in_transaction_timeout: Duration::ZERO,
    })
    .unwrap_err();
    assert!(!one_zero.contains("statement_timeout is 0"), "{one_zero}");
    assert!(
        one_zero.contains("idle_in_transaction_session_timeout is 0"),
        "{one_zero}"
    );
}

#[test]
fn explain_plan_check_rejects_big_seq_scans_and_allows_tiny_lookup_tables() {
    let seq_plan = vec![
        "Seq Scan on items  (cost=0.00..35.50 rows=1 width=16)".to_owned(),
        "  Filter: (code = 'Seq Scan on ignored'::text)".to_owned(),
    ];
    let parsed = parse_explain_plan(&seq_plan);
    assert!(!parsed.uses_index);
    assert_eq!(parsed.seq_scans, vec!["items"]);
    let err = check_plan_uses_index(
        "SELECT id FROM items WHERE code = 'x'",
        &seq_plan,
        &[("items".to_owned(), Some(1000))],
        BIG_TABLE_ROWS,
    )
    .unwrap_err();
    assert!(err.contains("big table `items`"), "{err}");
    assert!(err.contains("plan contains no index scan"), "{err}");

    let indexed_with_lookup = vec![
        "Hash Join  (cost=1.10..10.50 rows=1 width=32)".to_owned(),
        "  ->  Index Scan using items_code_idx on items i  (cost=0.28..8.30 rows=1 width=16)"
            .to_owned(),
        "  ->  Hash  (cost=1.03..1.03 rows=3 width=24)".to_owned(),
        "        ->  Seq Scan on statuses s  (cost=0.00..1.03 rows=3 width=24)".to_owned(),
    ];
    let parsed_join = parse_explain_plan(&indexed_with_lookup);
    assert!(parsed_join.uses_index);
    assert_eq!(parsed_join.seq_scans, vec!["statuses"]);
    assert!(
        check_plan_uses_index(
            "SELECT i.id, s.label FROM items i JOIN statuses s ON s.id = i.status_id WHERE i.code = 'x'",
            &indexed_with_lookup,
            &[("statuses".to_owned(), Some(3))],
            BIG_TABLE_ROWS,
        )
        .is_ok()
    );
}

#[test]
fn explain_plan_check_rejects_seq_scan_with_unknown_row_count() {
    let plan = [
        "Index Scan using other_idx on other  (cost=0.28..8.30 rows=1 width=16)".to_owned(),
        "  ->  Seq Scan on items  (cost=0.00..1.03 rows=3 width=24)".to_owned(),
    ];
    let err = check_plan_uses_index(
        "SELECT o.id FROM other o JOIN items i ON i.id = o.item_id",
        &plan,
        &[("items".to_owned(), None)],
        BIG_TABLE_ROWS,
    )
    .unwrap_err();
    assert!(err.contains("sequential scan on `items`"), "{err}");
    assert!(err.contains("row count unknown"), "{err}");
}
