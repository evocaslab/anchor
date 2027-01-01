---
name: anchor
description: Use the anchor Rust crate for PostgreSQL with sqlx - pool and URL, migrations, a version-based schema check, a readiness probe and throwaway test databases. Use when a Rust service depends on anchor, or when you add a database connection, migration check, readiness probe or database test to one.
license: MIT OR Apache-2.0
compatibility: anchor 0.1 or newer, sqlx 0.9, Rust 1.94 or newer
---

# anchor

anchor is a small Rust library: the PostgreSQL and sqlx basics a service needs. It applies no schema; the service
owns its migrations and SQL. docs/usage.md ("Use", "Test databases", "Words") and the crate docs are the reference.

## When to use

- `Cargo.toml` lists `anchor` (package `evocaslab-anchor`, from crates.io or a git tag): call it instead of writing pool, URL or schema-check
  code by hand.
- You add a database connection, a start-up schema check, a readiness probe or a database test to a Rust service.

## Steps

1. Add the dependency as the README "Install" section shows: a crates.io version or a git `tag`, never a branch;
   `features = ["testing"]` only in `[dev-dependencies]`.
2. Pool: `anchor::connect(url, &PoolConfig::new(max, acquire_timeout))`. URLs may be `postgres://`, `postgresql://` or
   `postgresql+driver://`; anything else is a `DbError::Config`. Every connection runs in UTC.
3. Migrations: embed them in the service (`static MIGRATOR: Migrator = sqlx::migrate!("./migrations")`). Only the
   release step calls `anchor::migrate`; the server calls `anchor::check_schema(&pool, &MIGRATOR)` at start and stops
   on `SchemaError::{Missing, Dirty, Behind, Gap}`. A database ahead of the binary passes.
4. Readiness: `anchor::is_up(&pool, timeout)` returns a bool within the limit. For a library sharing a database,
   `anchor::schema_check(&pool, prefix, expected_min, known_max)` returns a `SchemaStatus` for the readiness body.
5. Errors: map `DbError` and `SchemaError` to the service's own error type; `DbError::is_unique_violation("<constraint>")`
   tells a duplicate row apart.
6. Tests: `anchor::testing::admin_url_from_env("<YOUR_VAR>")`, then `TestDb::migrated(&admin, &MIGRATOR)` (or
   `TestDb::from_template` for speed); call `db.cleanup().await` at the end. Guard query quality in one line each with
   `assert_same_query_count(3, 30, setup, run)`, `assert_foreign_keys_indexed(&pool, exceptions)`,
   `assert_time_limits(&pool)`, and `assert_uses_index(&pool, sql)`. For upgrade matrix tests, use
   `anchor::testing::upgrade_and_dump` or `anchor::assert_upgrade_matches_snapshot!` against the previous tag's
   migrations directory (e.g. extracted via `git archive <tag> migrations | tar -x -C <dir>` or `git show`). For
   contract-step checks, assert `anchor::missing_columns(previous, head).is_empty()`.
7. Background jobs (feature `jobs`, from `v0.3.0`): follow the "Job queue" section of docs/usage.md; copy `sql/jobs.sql`
   into the service's migrations and make every handler idempotent.

## Rules

- Do not copy anchor's code into the service, and do not patch it with `[patch]`: a fix is a new anchor release.
- To upgrade, change the tag and read `CHANGELOG.md` between the two tags, the Migration lines first.
- This skill only edits the service's own Rust files and `Cargo.toml`; it runs no scripts and fetches nothing.
