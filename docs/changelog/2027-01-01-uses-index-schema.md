# fix/uses-index-schema

`assert_uses_index` passed a sequential scan of a big table when a small table of the same name came first on
`search_path`: the plan did not name the schema. It now reads `EXPLAIN (VERBOSE)`, which does, so the row count is
that of the scanned table and the failure names it as `schema.table`. The helper is not released yet.

- Tests: `assert_uses_index_judges_the_scanned_table_not_a_namesake_on_the_search_path` (`tests/database.rs`).
- `ARCHITECTURE.md` no longer calls the testing queries read-only: `assert_uses_index` runs `ANALYZE`.
- Item: `B-270101-uses-index-schema-false-pass`.
