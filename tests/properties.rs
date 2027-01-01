//! Property tests of the public pure functions: they complement the examples in `tests/practices.rs`, which pin
//! known cases; these search for the inputs nobody thought of (the org's `tdd` practice).

use std::time::Duration;

use anchor::SchemaError;
use anchor::jobs::{backoff_ceiling, full_jitter, random_unit};
use anchor::migrations::{compare_versions, evaluate_prefixed_versions, missing_columns};
use anchor::pool::normalize_url;
use anchor::testing::{
    ForeignKeyException, SessionTimeLimits, UnindexedForeignKey, check_plan_uses_index,
    check_query_counts, check_time_limits, check_unindexed_foreign_keys, parse_explain_plan,
    quote_ident, with_database,
};
use proptest::prelude::*;

proptest! {
    /// The ceiling never passes the cap, never shrinks with another attempt, and starts at the base (or the cap).
    #[test]
    fn a_backoff_ceiling_grows_up_to_its_cap(
        attempts in any::<i32>(),
        base in any::<u32>(),
        cap in any::<u32>(),
    ) {
        let (base, cap) = (Duration::from_millis(base.into()), Duration::from_millis(cap.into()));
        let ceiling = backoff_ceiling(attempts, base, cap);
        prop_assert!(ceiling <= cap);
        prop_assert!(ceiling >= base.min(cap));
        prop_assert!(backoff_ceiling(attempts.saturating_add(1), base, cap) >= ceiling);
        prop_assert_eq!(backoff_ceiling(1, base, cap), base.min(cap));
    }

    /// Jitter never panics and never exceeds the ceiling, whatever the draw.
    #[test]
    fn jitter_stays_within_the_ceiling(secs in any::<u64>(), unit in any::<f64>()) {
        let ceiling = Duration::from_secs(secs);
        prop_assert!(full_jitter(ceiling, unit) <= ceiling);
    }

    /// The built-in draw is a share: from 0, below 1.
    #[test]
    fn the_random_draw_is_a_share(_case in any::<u8>()) {
        let unit = random_unit();
        prop_assert!((0.0..1.0).contains(&unit));
    }

    /// The parser never panics, and what it accepts is a PostgreSQL URL without a `+driver` suffix.
    #[test]
    fn normalize_url_never_panics_and_only_returns_postgres_urls(input in ".*") {
        if let Ok(url) = normalize_url(&input) {
            prop_assert!(url.starts_with("postgresql://") || url.starts_with("postgres://"));
        }
    }

    /// Normalizing twice changes nothing.
    #[test]
    fn normalize_url_is_idempotent(driver in "[a-z_]{0,8}", rest in "[a-z0-9@:./]{0,30}", plus in any::<bool>()) {
        let suffix = if plus && !driver.is_empty() { format!("+{driver}") } else { String::new() };
        let input = format!("postgresql{suffix}://{rest}");
        let once = normalize_url(&input).unwrap();
        prop_assert_eq!(normalize_url(&once).unwrap(), once);
    }

    /// Quoting an identifier gives a quoted string whose inner quotes are doubled; unquoting returns the input.
    #[test]
    fn quote_ident_round_trips(name in ".*") {
        let quoted = quote_ident(&name);
        prop_assert!(quoted.starts_with('"') && quoted.ends_with('"') && quoted.len() >= 2);
        let inner = &quoted[1..quoted.len() - 1];
        prop_assert_eq!(inner.replace("\"\"", "\""), name);
    }

    /// The database name is replaced and the query kept, whatever the old name was.
    #[test]
    fn with_database_replaces_the_name_and_keeps_the_query(
        old in "[a-z0-9_]{1,12}",
        new in "[a-z0-9_]{1,12}",
        query in proptest::option::of("[a-z0-9=&]{1,16}"),
    ) {
        let tail = query.as_ref().map_or_else(String::new, |q| format!("?{q}"));
        let url = format!("postgresql://user:pw@host:5432/{old}{tail}");
        let expected = format!("postgresql://user:pw@host:5432/{new}{tail}");
        prop_assert_eq!(with_database(&url, &new), expected);
    }

    /// Applying every embedded version, plus any extras (a database ahead of the binary), always passes.
    #[test]
    fn a_database_with_every_embedded_version_passes(
        embedded in proptest::collection::vec(1_i64..1000, 0..20),
        extra in proptest::collection::vec(1_i64..2000, 0..5),
    ) {
        let mut applied = embedded.clone();
        applied.extend(extra);
        prop_assert!(compare_versions(&embedded, &applied, &[]).is_ok());
    }

    /// Any failed row is reported first, as the lowest failed version, whatever else is wrong.
    #[test]
    fn a_failed_row_is_always_dirty_with_the_lowest_version(
        embedded in proptest::collection::vec(1_i64..1000, 0..10),
        applied in proptest::collection::vec(1_i64..1000, 0..10),
        failed in proptest::collection::vec(1_i64..1000, 1..5),
    ) {
        let lowest = *failed.iter().min().unwrap();
        let result = compare_versions(&embedded, &applied, &failed);
        match result {
            Err(SchemaError::Dirty { version }) => prop_assert_eq!(version, lowest),
            other => prop_assert!(false, "expected Dirty, got {other:?}"),
        }
    }

    /// A reported gap lists exactly the embedded versions that are not applied, ascending and without repeats.
    #[test]
    fn a_gap_lists_the_missing_versions_ascending(
        embedded in proptest::collection::vec(1_i64..50, 1..15),
        applied in proptest::collection::vec(1_i64..50, 0..15),
    ) {
        match compare_versions(&embedded, &applied, &[]) {
            Ok(()) => prop_assert!(embedded.iter().all(|v| applied.contains(v))),
            Err(SchemaError::Behind { applied: newest, expected }) => {
                prop_assert!(newest < expected);
                prop_assert_eq!(expected, *embedded.iter().max().unwrap());
            }
            Err(SchemaError::Gap { versions }) => {
                prop_assert!(versions.windows(2).all(|w| w[0] < w[1]));
                prop_assert!(versions.iter().all(|v| embedded.contains(v) && !applied.contains(v)));
                prop_assert!(embedded.iter().all(|v| applied.contains(v) || versions.contains(v)));
            }
            Err(other) => prop_assert!(false, "unexpected {other:?}"),
        }
    }

    /// `evaluate_prefixed_versions` is ok exactly when there is no failed row and the newest applied version is
    /// inside `expected_min..=known_max`.
    #[test]
    fn prefixed_schema_check_matches_window_and_dirty(
        expected_min in 0_i64..20,
        known_max in 0_i64..20,
        applied in proptest::collection::vec(1_i64..30, 0..10),
        failed in proptest::collection::vec(1_i64..30, 0..5),
    ) {
        let status = evaluate_prefixed_versions("lib_", expected_min, known_max, &applied, &failed);
        let newest = applied.iter().max().copied().unwrap_or(0);
        let dirty = failed.iter().min().copied();
        prop_assert_eq!(status.applied, newest);
        prop_assert_eq!(status.dirty, dirty);
        prop_assert_eq!(
            status.ok,
            dirty.is_none() && newest >= expected_min && newest <= known_max
        );
    }

    /// A snapshot compared against itself has no missing columns, and missing columns are always sorted and unique.
    #[test]
    fn missing_columns_is_reflexive_and_sorted(
        prev in proptest::collection::vec("[a-z]{1,6}\\.[a-z]{1,6}", 0..10),
        head in proptest::collection::vec("[a-z]{1,6}\\.[a-z]{1,6}", 0..10),
    ) {
        let prev_dump = prev.iter().map(|c| format!("{c} text nullable")).collect::<Vec<_>>().join("\n");
        let head_dump = head.iter().map(|c| format!("{c} text nullable")).collect::<Vec<_>>().join("\n");
        prop_assert!(missing_columns(&prev_dump, &prev_dump).is_empty());
        let missing = missing_columns(&prev_dump, &head_dump);
        prop_assert!(missing.windows(2).all(|w| w[0] < w[1]));
    }

    /// Equal non-empty statement lists pass `check_query_counts`, while repeating one statement extra times fails
    /// and names that statement.
    #[test]
    fn check_query_counts_accepts_constant_and_flags_growth(
        base in proptest::collection::vec("SELECT [a-z_]{1,8}", 1..8),
        extra in "SELECT [a-z_]{1,8} WHERE id = \\$1",
        repeats in 1_usize..10,
    ) {
        prop_assert!(check_query_counts(3, &base, 30, &base).is_ok());
        let mut larger = base.clone();
        larger.extend(std::iter::repeat_n(extra.clone(), repeats));
        let err = check_query_counts(3, &base, 30, &larger).unwrap_err();
        prop_assert!(err.contains(&extra));
    }

    /// Excepting every unindexed constraint with a non-empty reason passes; leaving any out fails and names it.
    #[test]
    fn check_unindexed_foreign_keys_matches_exceptions(
        names in proptest::collection::btree_set("[a-z]{1,8}_fkey", 1..8),
    ) {
        let items: Vec<UnindexedForeignKey> = names
            .iter()
            .map(|constraint| UnindexedForeignKey {
                schema: "public".to_owned(),
                table: "t".to_owned(),
                constraint: constraint.clone(),
                columns: vec!["ref_id".to_owned()],
            })
            .collect();
        let all: Vec<ForeignKeyException<'_>> = items
            .iter()
            .map(|fk| ForeignKeyException::new(&fk.constraint, "justified"))
            .collect();
        prop_assert!(check_unindexed_foreign_keys(&items, &all).is_ok());

        let err = check_unindexed_foreign_keys(&items, &all[1..]).unwrap_err();
        prop_assert!(err.contains(&items[0].constraint));
    }

    /// `check_time_limits` passes iff both timeouts are non-zero.
    #[test]
    fn check_time_limits_passes_iff_both_non_zero(stmt_ms in 0_u64..100_000, idle_ms in 0_u64..100_000) {
        let limits = SessionTimeLimits {
            statement_timeout: Duration::from_millis(stmt_ms),
            idle_in_transaction_timeout: Duration::from_millis(idle_ms),
        };
        prop_assert_eq!(check_time_limits(limits).is_ok(), stmt_ms > 0 && idle_ms > 0);
    }

    /// `parse_explain_plan` never panics and returns sorted, unique sequential-scan targets; `check_plan_uses_index`
    /// always rejects a sequential scan on a table at or above the threshold.
    #[test]
    fn explain_plan_helpers_are_total_and_enforce_threshold(
        lines in proptest::collection::vec(".*", 0..12),
        table in "[a-z][a-z0-9_]{0,10}",
        rows in 0_u64..500,
        threshold in 1_usize..200,
    ) {
        let summary = parse_explain_plan(&lines);
        prop_assert!(summary.seq_scans.windows(2).all(|w| w[0] < w[1]));

        let plan = vec![
            "Index Scan using idx on other  (cost=0.1..1.0 rows=1 width=8)".to_owned(),
            format!("  ->  Seq Scan on {table}  (cost=0.0..10.0 rows=1 width=8)"),
        ];
        let result = check_plan_uses_index("SELECT 1", &plan, &[(table, Some(rows))], threshold);
        prop_assert_eq!(result.is_ok(), rows < u64::try_from(threshold).unwrap_or(u64::MAX));
    }
}
