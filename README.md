# anchor

anchor is a Rust library with the PostgreSQL and sqlx basics for Rust services that use sqlx.

- **What.** A connection pool, URL handling, migrations, a version-based schema check, a readiness probe and
  throwaway test databases.
- **Why.** It has no schema, queries or error mapping of its own, so any sqlx service can use it. The schema check
  compares versions, not counts, so a database ahead of the binary (rolling deploy) passes.
- **How.** Add `anchor` as a git dependency pinned to a tag, with `package = "evocaslab-anchor"` (see
  [Install](#install)), then call `anchor::connect` and `anchor::check_schema`.

Part of [evocaslab](https://github.com/evocaslab); rules for its shared libraries: HQ
[shared-libraries](https://github.com/evocaslab/hq/blob/main/practices/shared-libraries.md). Docs site:
`docs/site/`, served at `https://docs.evocaslab.com/anchor/` once Pages is enabled (the workflow waits in
`.github/workflow-drafts/pages.yml` until then).

## Install

A git dependency pinned to a tag, never a branch (`Cargo.lock` records the commit). The package is named
`evocaslab-anchor` (the umbrella prefix, HQ
[naming-and-rebrand](https://github.com/evocaslab/hq/blob/main/practices/naming-and-rebrand.md)); the alias key keeps
`use anchor::...` in your code:

```toml
[dependencies]
anchor = { git = "https://github.com/evocaslab/anchor", tag = "v0.3.0", package = "evocaslab-anchor" }
sqlx = { version = "0.9.0", default-features = false, features = ["runtime-tokio", "postgres", "migrate", "macros"] }

[dev-dependencies]
anchor = { git = "https://github.com/evocaslab/anchor", tag = "v0.3.0", package = "evocaslab-anchor", features = ["testing"] }
```

Tags up to `v0.2.0` still name the package `anchor`: drop the `package` key when you pin one of them.

anchor pulls sqlx 0.9 with `postgres`, `migrate`, `runtime-tokio` and `tls-rustls`; the consumer adds `macros` (for
`sqlx::migrate!`) and whatever column types it needs (`uuid`, `chrono`, `json`).

## Use

| Module | What |
| --- | --- |
| `pool` | `PoolConfig::new(max, acquire_timeout)` (every knob is a field, documented values for the rest; `.with_session_timeouts(statement, idle_in_transaction)` sets PostgreSQL's `statement_timeout` and `idle_in_transaction_session_timeout` on every connection), `connect` (checks the server), `connect_lazy`, `connect_options`, `normalize_url` |
| `migrations` | `migrate`, `head_version`, `check_schema` -> `SchemaError::{Missing, Dirty, Behind, Gap, Db}`, `compare_versions` (pure), `is_up(pool, timeout)` |
| `error` | `DbError` (`Sqlx`, `Migrate`, `Config`), `begin(pool)`, `DbError::is_unique_violation(constraint)` |
| `testing` (feature) | `TestDb::{from_template, migrated, empty}` + `cleanup()`, `admin_url_from_env(var)` |

URLs: `postgresql://`, `postgres://` and the Python forms `postgresql+psycopg://` (any `+driver`) are accepted, anything
else is an error. Every connection sets the session `TimeZone` to `UTC`.

`check_schema` compares versions, not counts: the migrations table exists, no row failed, the newest applied version
reaches the head and every embedded version is applied. A database ahead of the binary (rolling deploy) passes.

```rust,no_run
use std::time::Duration;
use anchor::{PoolConfig, SchemaError};
use sqlx::migrate::Migrator;

static MIGRATOR: Migrator = sqlx::migrate!("./tests/migrations");

# async fn run(url: &str) -> Result<(), Box<dyn std::error::Error>> {
let config = PoolConfig::new(10, Duration::from_secs(5))
    .with_session_timeouts(Duration::from_secs(30), Duration::from_secs(60));
let pool = anchor::connect(url, &config).await?;
match anchor::check_schema(&pool, &MIGRATOR).await {
    Ok(()) => {}
    Err(SchemaError::Behind { applied, expected }) => eprintln!("run migrate: {applied} < {expected}"),
    Err(other) => return Err(other.into()),
}
// readiness: keel::health::Check::new("database", anchor::is_up(&pool, Duration::from_secs(2)).await)
# Ok(())
# }
```

### Test databases

The caller names the environment variable, so no service name is baked in:

```rust,ignore
let admin = anchor::testing::admin_url_from_env("MYAPP__TEST__DATABASE_URL")?; // server where CREATE DATABASE works
let db = anchor::testing::TestDb::migrated(&admin, &MIGRATOR).await?;           // random name, migrated
// or, fast (milliseconds), from a template migrated once and not in use:
let db = anchor::testing::TestDb::from_template(&admin, "myapp_template").await?;
// db.pool, db.url (the admin URL's ?query is kept), then:
db.cleanup().await?; // also best effort in Drop, for a test that panics
```

The server is retried for twenty seconds (40 x 500 ms) for a container that is still starting.
`scripts/quality/with-postgres.sh` shows how a repo starts a throwaway server for its gate.

## Words

One word can mean two things: what the library means, and what its callers (teleporto, optiomni and others) mean.
anchor owns the first; each caller maps it to its own language
([HQ service-boundaries](https://github.com/evocaslab/hq/blob/main/practices/service-boundaries.md)). Nothing is split.

| Word | Inside anchor | In the callers |
| --- | --- | --- |
| schema | the set of migration versions applied to the database (`check_schema` compares versions only) | tables, columns and queries: owned by the caller, anchor has none |
| migration | an embedded `sqlx` version number, applied or not; down migrations are ignored | the SQL files and their meaning |
| error | `DbError` / `SchemaError`: what went wrong with the database or config | mapped to the caller's own error type and HTTP or CLI answer |
| ready | `is_up`: the server answers within a limit | the service's readiness route, which may add its own checks |
| test database | a throwaway database (`TestDb`, feature `testing`) | a fixture; the caller decides what to seed |

## Migrating from each repo's copy

- **teleporto** (`backend/src/db.rs`, `testing.rs`): `db::connect(url)` becomes `anchor::connect(url, &PoolConfig::new(10,
  5s))`; `db::migrate`, `head_version`, `check_schema` pass `&MIGRATOR` and map `SchemaError::{Missing, Behind}` to the
  old `Behind`, `Dirty` to `Dirty` (its `Missing` was `Behind { have: 0 }`); `is_up(pool)` becomes
  `anchor::is_up(pool, 2s)`. `testing::create_database` becomes `TestDb::migrated(&admin, &MIGRATOR)` (the `?query`
  of the URL is handled). Keep the auth service helpers in `testing.rs`.
- **optiomni** (`optiomni-store/src/lib.rs`, `testing.rs`): replace `Store::connect/connect_lazy/migrate/check_schema`
  with the anchor calls (pool 8 connections, lazy 2 in tests); the count-based `check_schema` becomes the version based
  one and `SchemaBehind { applied, expected }` maps from `SchemaError::Behind`/`Gap`. `TestDb::new` becomes
  `TestDb::migrated(&url_from_env("OPTIOMNI__TEST__DATABASE_URL"), &MIGRATOR)`, then `Store::from_pool(db.pool)`.
- **An app with template databases**: its `connect_options` and `open` become `anchor::connect_options` /
  `anchor::connect` with `PoolConfig::new(4, 5s)`; the template scratch databases become `TestDb::from_template(&admin,
  "<template db>")` (one test-template URL supplies both: split its database name off with the URL). An Alembic
  revision check stays in the app: anchor checks sqlx migrations only.

## Upgrading

1. Change `tag = "vX.Y.Z"` in the consumer's `Cargo.toml`, run `cargo update -p evocaslab-anchor`.
2. Read [CHANGELOG.md](CHANGELOG.md) between the two tags, the **Migration** lines first.
3. Run the consumer's gate and its compatibility test; if red, stay on the old tag and file an item.

A fix needed in the library is a branch here and a new patch release, never a `[patch]` in the consumer.

## Develop

```bash
just setup-all   # tools, hooks (needs rustup; cargo-deny, -shear, -semver-checks via `cargo install --locked`)
just q-fast      # edit loop
just q-check     # full gate: fmt, clippy -D warnings, doc, tests, cargo-shear, cargo-deny, script checks
just release 0.2.0        # on a clean main with a green gate: tag v0.2.0 (add `push` to push it)
```

The public API is the exported items, the cargo features and the config keys. `just q-semver` checks it against the
last tag with `cargo-semver-checks`; `just release` runs it too. Tags are never moved or deleted.

CI: `.github/workflows/check.yml` runs `just q-check` on every push to `main` and every pull request;
`.github/workflows/release.yml` turns a `v*` tag that equals the `Cargo.toml` version into a GitHub release.
`just q-bulwark` runs the bulwark static scan (public preset; needs `bulwark` on PATH and `BULWARK_RULES` set to its
rules directory). Who uses the library for what: [docs/use-cases.md](docs/use-cases.md).

## Use with AI agents

The repo ships one agent skill, [skills/anchor/SKILL.md](skills/anchor/SKILL.md): how an agent adds anchor to a Rust
service and uses the pool, schema check, readiness probe and test databases. It runs no scripts and fetches nothing.
Copy the `skills/anchor` folder into your agent's skills directory (for Claude Code, `.claude/skills/`) to use it. This
repo's own rules for agents are in [AGENTS.md](AGENTS.md).

## License

Either of the Apache License 2.0 ([LICENSE-APACHE](LICENSE-APACHE)) or the MIT license ([LICENSE-MIT](LICENSE-MIT)),
at your option (SPDX `MIT OR Apache-2.0`).

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as
defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

## Needs

Generated from `needs.yaml` (`scripts/needs.py render`).

<!-- needs:begin (generated by scripts/needs.py render; do not edit) -->
| Need | Contexts | Level | Why |
| --- | --- | --- | --- |
| `git` (tool) | develop, ci, release | required | version control and worktrees |
| `uv` (tool) | develop, test, ci | required | runs the Python tools, helper scripts and the hooks |
| `python` (tool) | develop, test, ci | required | the interpreter uv installs for the gate scripts |
| `just` (tool) | develop, test, ci, release | required | every command is a recipe |
| `prek` (tool) | develop, ci | required | runs the gate hooks (.pre-commit-config.yaml) |
| `cargo` (tool) | develop, test, ci, release | required | builds, lints and tests the crate |
| `cargo-deny` (tool) | develop, ci | required | the gate checks advisories, licenses and sources (cargo deny check) |
| `cargo-shear` (tool) | develop, ci | required | the gate fails on an unused dependency (cargo shear) |
| `cargo-semver-checks` (tool) | develop, release | optional | catches an accidental API break against the last tag |
| `node` (tool) | develop | optional | the markdownlint hook runs on Node |
| `gh` (tool) | develop, release | required | pull requests and issues and registry clones |
| `tmux` (tool) | develop | optional | hosts the Claude Code sessions (just cc-1) |
| `claude` (tool) | develop | optional | Claude Code is the agent that works in this repo |
| `docker` (tool) | develop, test, ci (db-tests) | optional | the database tests start a throwaway Postgres (scripts/quality/with-postgres.sh) |
| `docker-daemon` (service) | develop, test, ci (db-tests) | optional | the database tests run against a real Postgres 18 in a container |
| `ANCHOR_TEST_DATABASE_URL` (env) | develop, test (db-tests) | optional | reuse a running Postgres (a CI service container or a dev server) for the database tests |
| `crates.io,static.crates.io,github.com,registry-1.docker.io` (network) | develop, test, ci, release | required | the first build fetches crates and the advisory db; releases push a tag |
<!-- needs:end -->
