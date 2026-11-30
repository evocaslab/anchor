# User stories: anchor

Reviewed against the code on 2026-11-30.

One entry per goal a Rust service (or its tests) reaches with anchor, the Given/When/Then lines that confirm it, and
the test that proves it. Status: `built` (every line names a test that exists), `partial`, `planned`, `gap`. The
short table of the same goals with the calls that serve them is [use-cases.md](use-cases.md).

## Index

| Id | Goal | Actor | Status |
| --- | --- | --- | --- |
| US-1 | open a pool from the configured URL in any usual spelling | Rust service | built |
| US-2 | get timestamps in UTC and capped session timeouts | Rust service | built |
| US-3 | refuse a database behind my migrations, accept one ahead | Rust service at start | built |
| US-4 | answer a readiness probe within a limit | Rust service | built |
| US-5 | tell a duplicate row from other database errors | Rust service | built |
| US-6 | get a fresh migrated database per test | test suite | built |

## US-1: open a pool from the configured URL in any usual spelling

```yaml
schema: 1
id: US-1
actor: Rust service
goal: open a pool from the configured URL in any usual spelling
why: so that one config value works for the Rust and the Python tools
status: built
accept:
  - gwt: Given a postgresql+psycopg URL, when it is normalized, then the driver suffix is dropped.
    test: a_python_driver_suffix_is_dropped
  - gwt: Given a URL that is not PostgreSQL, when it is normalized, then it is an error, not a guess.
    test: a_url_that_is_not_postgres_fails_loudly
  - gwt: Given a lazy pool, when it is built, then the server is not contacted.
    test: a_lazy_pool_does_not_touch_the_server
proof:
  cmd: cargo test --all-features --locked --test practices
```

## US-2: get timestamps in UTC and capped session timeouts

```yaml
schema: 1
id: US-2
actor: Rust service
goal: get timestamps in UTC and capped session timeouts
why: so that times compare alike everywhere and a stuck statement cannot hold locks for ever
status: built
accept:
  - gwt: Given any URL, when the connection options are built, then the session TimeZone is UTC.
    test: connections_are_forced_to_utc
  - gwt: Given session timeouts on the pool config, when the options are built, then they are startup options in milliseconds after the time zone.
    test: session_timeouts_become_millisecond_startup_options_after_utc
proof:
  cmd: cargo test --all-features --locked --test practices
```

## US-3: refuse a database behind my migrations, accept one ahead

```yaml
schema: 1
id: US-3
actor: Rust service at start
goal: refuse a database behind my migrations, accept one ahead
why: so that a forgotten migration stops the start and a rolling deploy still works
status: built
accept:
  - gwt: Given a database at the head version, when the schema is checked, then it passes.
    test: a_database_at_the_head_passes
  - gwt: Given a database ahead of the binary, when the schema is checked, then it passes.
    test: a_database_ahead_of_the_binary_passes
  - gwt: Given a database behind the head, when the schema is checked, then the error names both versions.
    test: a_database_behind_the_head_says_both_versions
  - gwt: Given a real database with a deleted, missing or failed row, when the schema is checked, then it is a gap, behind or dirty.
    test: a_missing_head_row_is_behind_a_deleted_middle_row_is_a_gap_a_failed_row_is_dirty
proof:
  cmd: just q-check
```

## US-4: answer a readiness probe within a limit

```yaml
schema: 1
id: US-4
actor: Rust service
goal: answer a readiness probe within a limit
why: so that a hung database makes the probe fail instead of hang
status: built
accept:
  - gwt: Given a migrated database, when is_up runs with a limit, then it answers true.
    test: a_migrated_database_passes_the_schema_check_and_answers
proof:
  cmd: just q-check
```

## US-5: tell a duplicate row from other database errors

```yaml
schema: 1
id: US-5
actor: Rust service
goal: tell a duplicate row from other database errors
why: so that I can answer "already exists" instead of a server error
status: built
accept:
  - gwt: Given a unique violation on a named constraint, when it is matched by that name, then it is a unique violation.
    test: a_unique_violation_is_matched_by_constraint_name
  - gwt: Given any other database error, when it is matched, then it is not a unique violation.
    test: other_errors_are_not_unique_violations
proof:
  cmd: cargo test --all-features --locked --test practices
```

## US-6: get a fresh migrated database per test

```yaml
schema: 1
id: US-6
actor: test suite
goal: get a fresh migrated database per test
why: so that tests run in parallel without sharing state
status: built
accept:
  - gwt: Given an admin URL, when TestDb::empty runs, then the new database has no migrations and the check says missing.
    test: an_unmigrated_database_is_missing
  - gwt: Given the testing feature, when the crate is built without it, then no test helper is compiled in.
    test: testing_is_a_feature_and_off_by_default
proof:
  cmd: just q-check
```
