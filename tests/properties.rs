//! Property tests of the public pure functions: they complement the examples in `tests/practices.rs`, which pin
//! known cases; these search for the inputs nobody thought of ([HQ tdd](https://github.com/evocaslab/hq/blob/main/practices/tdd.md#property-based-tests)).

use anchor::SchemaError;
use anchor::migrations::compare_versions;
use anchor::pool::normalize_url;
use anchor::testing::{quote_ident, with_database};
use proptest::prelude::*;

proptest! {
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
}
