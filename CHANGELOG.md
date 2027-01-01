# Changelog

All notable changes to this library. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versions: [SemVer](https://semver.org/) (breaking = major, minor while `0.x`).
Every major version carries a **Migration** line: what a consumer changes to upgrade.

## [Unreleased]

### Added: logo

- A logo (a letter mark in the family colours), favicon and icon files, built from `brand/brand.yaml`.

### Added

- `migrations`: `schema_check(pool, prefix, expected_min, known_max)` and `evaluate_prefixed_versions` returning
  `SchemaStatus` for prefixed migration histories in `_sqlx_migrations` (the prefix is spelled as in the file name,
  `billing_`);
  `schema_dump(pool, schema)` for deterministic column snapshots (excluding `_sqlx_migrations`); `missing_columns` for
  contract-step checks between releases.
- Feature `testing`: `upgrade_and_dump(admin_url, from_dir, head, schema)` and the
  `assert_upgrade_matches_snapshot!` macro to verify upgrades from a previous release tag's migrations directory match
  the committed head snapshot.
- Feature `testing`: query-quality test helpers — `assert_same_query_count` (plus `count_queries` and
  `check_query_counts`) to catch N+1 query loops from sqlx's `sqlx::query` tracing events and print repeated
  statements; `assert_foreign_keys_indexed` (plus `unindexed_foreign_keys`, `ForeignKeyException`, and
  `check_unindexed_foreign_keys`) to check the PostgreSQL catalogue for unindexed or partially indexed foreign keys;
  `assert_time_limits` (plus `session_time_limits` and `check_time_limits`) to verify `statement_timeout` and
  `idle_in_transaction_session_timeout` are non-zero; and `assert_uses_index` (plus `parse_explain_plan` and
  `check_plan_uses_index`) to verify `EXPLAIN` plans use an index without sequentially scanning a big table. Feature
  `testing` now enables `dep:tracing` (already a transitive dependency of `sqlx-core`).
- `REUSE.toml` and `reuse lint` in the gate, `TRADEMARKS.md` (name policy) and `CONTRIBUTING.md` (DCO sign-off); docs
  are CC BY 4.0 (licence option B).

### Fixed

- `run_worker` drops a job whose lease ran out because the database could not be reached. Before, it kept running the
  job next to the worker that had taken it over.
- `run_worker` refuses two handlers of the same kind (`DbError::Config`). Before, the second one was never called.

## [0.3.0] - 2026-12-14

### Added

- Feature `jobs`: a job queue in PostgreSQL (`anchor::jobs`, `anchor::worker`) with leases, heartbeats, backoff with
  full jitter and a cap, dead jobs, `list_dead`, `retry` and `prune`. Copy `sql/jobs.sql` into your own migrations;
  anchor applies nothing. Off by default, so nothing changes for a consumer that does not enable it.
- Feature `jobs`: `enqueue_unique` and `enqueue_unique_in` take a dedupe key. While a job of the same kind and key is
  queued or running, they add nothing and return its id. `retry` now returns `false` for a dead job whose key such a
  job holds. **Migration** (only for a consumer that copied `sql/jobs.sql` before this change; `retry` needs it too),
  in a new migration of your own:

  ```sql
  ALTER TABLE anchor_jobs ADD COLUMN dedupe_key text CHECK (length(dedupe_key) BETWEEN 1 AND 200);
  CREATE UNIQUE INDEX anchor_jobs_dedupe ON anchor_jobs (kind, dedupe_key) WHERE state IN ('queued', 'running');
  ```

### Changed

- `just release` refuses when the latest finished run of any workflow on `main` (T3 `check`, T4 `nightly`) is not
  green (`scripts/release/check-ci.sh`, reads `gh run list`). It also refuses when `gh` or `jq` is missing or not
  logged in, unless `ANCHOR_RELEASE_SKIP_CI_CHECK=1` is set; a red run is never overridden. Before this only the
  local gate record was checked, so a red nightly did not stop a tag.
- The crate can be published to crates.io as `evocaslab-anchor`: the release workflow has a `publish` job that stays
  off until the repo variable `PUBLISH_CRATES` is `true`. The package holds the sources, `sql/`, the README, the
  changelog, the security policy and the licenses only.
- The package is named `evocaslab-anchor` (umbrella prefix before the repo goes public); `[lib] name = "anchor"`
  keeps the import name. **Migration**: add `package = "evocaslab-anchor"` to the `anchor = { git = ... }` key,
  move the tag pin and run `cargo update -p evocaslab-anchor`; code keeps `use anchor::...`.

## [0.2.0] - 2026-11-27

### Added

- Session timeouts: `PoolConfig` fields `statement_timeout` and `idle_in_transaction_timeout` (`None` by default:
  the server's setting), `PoolConfig::with_session_timeouts(statement, idle_in_transaction)`, and
  `PoolConfig::connect_options(url)`; `connect` and `connect_lazy` send them as startup options in milliseconds on every
  pooled connection (`Duration::ZERO` turns a limit off, for a migration run). HQ database-performance asks every
  service to set both; before this a consumer rebuilt `PgPoolOptions` itself.

### Changed

- `PoolConfig` has two more public fields. **Migration**: a struct literal adds `statement_timeout: None,
  idle_in_transaction_timeout: None` (or builds from `PoolConfig::new`); move the tag pin to `v0.2.0` and run
  `cargo update -p anchor`.

## [0.1.1] - 2026-11-26

### Added

- Property tests of the pure public functions (`tests/properties.rs`, `proptest` as a dev-dependency only); no
  change for consumers.
- Brand kit: `brand/brand.yaml` (name, EvoCASLab umbrella colours, no own mark) and the brand book `docs/brand.md`.

### Changed

- Fresh public history: the repo starts again from one commit of this tree under the org identity; the old
  history and tags up to v0.1.0 stay in the private archive repo `anchor-history`. **Migration**: move the
  git tag pin to `v0.1.1` (older tags are not in this repo) and run `cargo update -p anchor`.
- License: `MIT OR Apache-2.0` (was proprietary); `LICENSE`, `LICENSE-MIT` and `LICENSE-APACHE` at the root.
- `check_schema` builds its `SELECT` only from a migrations table name that is a plain, optionally schema-qualified
  identifier; any other name set on the `Migrator` is a `SchemaError::Db(DbError::Config)` instead of raw SQL text.
  The default `_sqlx_migrations` is unaffected.
- `Cargo.lock`: sqlx 0.9.1, `url` 2.5.9 (RUSTSEC-2026-0592) and `libsqlite3-sys` 0.39.1 (RUSTSEC-2026-0459, locked
  but not built: anchor enables no sqlite feature). A consumer's own lock file decides its versions.

### Fixed

- `testing`: the best-effort drop of a `TestDb` that was not cleaned up gives up after 3 attempts (100 ms apart) and
  5 s at most, instead of retrying for up to 20 s when the server is gone. `cleanup()` and the creation of a database
  keep the 40 x 500 ms connect retry.

## [0.1.0] - 2026-11-02

### Added

- `pool`: `PoolConfig` (all pool settings explicit), `connect`, `connect_lazy`, `connect_options`, `normalize_url`
  (`postgresql+psycopg://` style prefixes accepted, other schemes refused, `TimeZone=UTC` forced).
- `migrations`: `migrate`, `head_version`, `check_schema` by version (`SchemaError::{Missing, Dirty, Behind, Gap, Db}`,
  finds gap-filled history that a count misses), `compare_versions`, `is_up` for readiness probes.
- `error`: `DbError`, `begin`, `DbError::is_unique_violation(constraint)`.
- Feature `testing`: `TestDb::{from_template, migrated, empty}`, `cleanup()` and best-effort drop on `Drop`,
  `admin_url_from_env(var)`, connect retry (40 x 500 ms).
- The practices as tests in `tests/practices.rs`; tests against a real server in `tests/database.rs`
  (`ANCHOR_TEST_DATABASE_URL`, started by `scripts/quality/with-postgres.sh` in the gate).

[Unreleased]: https://github.com/evocaslab/anchor/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/evocaslab/anchor/releases/tag/v0.1.0
