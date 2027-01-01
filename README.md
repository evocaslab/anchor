# anchor

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/generated/wordmark-dark.svg">
  <img alt="anchor logo" src="brand/generated/wordmark.svg" height="56">
</picture>

<!-- dossier:readme-badges:start -->

[![CI](https://github.com/evocaslab/anchor/actions/workflows/check.yml/badge.svg)](https://github.com/evocaslab/anchor/actions/workflows/check.yml) [![Release](https://img.shields.io/github/v/tag/evocaslab/anchor?sort=semver&label=release)](https://github.com/evocaslab/anchor/tags) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/evocaslab/anchor/blob/HEAD/LICENSE) ![MSRV 1.94](https://img.shields.io/badge/MSRV-1.94-blue)

<!-- dossier:readme-badges:end -->

anchor is a Rust library for services that keep data in PostgreSQL through [sqlx](https://github.com/launchbadge/sqlx).
It holds the parts such services otherwise copy from each other:

- `connect`: a connection pool with timeouts, for the usual forms of a PostgreSQL URL.
- `check_schema`: at start, is the database missing a migration this binary needs? A newer database passes, so a
  rolling deploy works.
- `is_up`: does the database answer within a limit, for a readiness route.
- `testing::TestDb`: a throwaway database per test (feature `testing`).
- [Job queue](#job-queue): background work saved in the same transaction as your own change, with retries (feature
  `jobs`).

sqlx itself already opens pools and applies migrations. If that is all you need, use it alone. anchor writes none of
your tables or queries. Other libraries for this, and when to pick them:
[WHY.md](https://github.com/evocaslab/anchor/blob/main/WHY.md).

Status: beta. While the version is `0.x`, a minor version may break the API; [CHANGELOG.md](CHANGELOG.md) marks such a
change with a **Migration** line. API: [docs.rs](https://docs.rs/evocaslab-anchor). Reasons behind the design:
[decision records](docs/decisions/). Part of [evocaslab](https://github.com/evocaslab).

## Install

The package is named `evocaslab-anchor` (the organization prefix); the alias key keeps
`use anchor::...` in your code. From [crates.io](https://crates.io/crates/evocaslab-anchor), for versions published
there (the first is 0.3.0):

```toml
[dependencies]
anchor = { version = "0.3.0", package = "evocaslab-anchor" }
sqlx = { version = "0.9.0", default-features = false, features = ["runtime-tokio", "postgres", "migrate", "macros"] }

[dev-dependencies]
anchor = { version = "0.3.0", package = "evocaslab-anchor", features = ["testing"] }
```

Or a git dependency pinned to a tag, never a branch (`Cargo.lock` records the commit):

<!-- dossier:readme-install:start -->

```toml
[dependencies]
anchor = { package = "evocaslab-anchor", git = "https://github.com/evocaslab/anchor", tag = "v0.3.0" }
```

<!-- dossier:readme-install:end -->

Tags up to `v0.2.0` still name the package `anchor`: drop the `package` key when you pin one of them.

anchor pulls sqlx 0.9 with `postgres`, `migrate`, `runtime-tokio` and `tls-rustls`; the consumer adds `macros` (for
`sqlx::migrate!`) and whatever column types it needs (`uuid`, `chrono`, `json`).

## Use

| Module | What |
| --- | --- |
| `pool` | `PoolConfig::new(max, acquire_timeout)` (every knob is a field, documented values for the rest; `.with_session_timeouts(statement, idle_in_transaction)` sets PostgreSQL's `statement_timeout` and `idle_in_transaction_session_timeout` on every connection), `connect` (checks the server), `connect_lazy`, `connect_options`, `normalize_url` |
| `migrations` | `migrate`, `head_version`, `check_schema` -> `SchemaError::{Missing, Dirty, Behind, Gap, Db}`, `compare_versions` (pure), `is_up(pool, timeout)`; unreleased on `main`: `schema_check(pool, prefix, expected_min, known_max)` -> `SchemaStatus`, `evaluate_prefixed_versions` (pure), `schema_dump(pool, schema)`, `missing_columns(previous, head)` (pure) |
| `error` | `DbError` (`Sqlx`, `Migrate`, `Config`), `begin(pool)`, `DbError::is_unique_violation(constraint)` |
| `testing` (feature) | `TestDb::{from_template, migrated, empty}` + `cleanup()`, `admin_url_from_env(var)`; unreleased on `main`: `upgrade_and_dump(admin_url, from_dir, head, schema)`, `assert_upgrade_matches_snapshot!`, `assert_same_query_count`, `assert_foreign_keys_indexed`, `assert_time_limits`, `assert_uses_index` |
| `jobs` (feature) | `enqueue`, `enqueue_in`, `enqueue_unique`, `enqueue_unique_in`, `claim`, `extend`, `complete`, `fail`, `release`, `heartbeat`, `worker_alive`, `prune`, `list_dead`, `retry`, `Backoff`, `SCHEMA_SQL` |
| `worker` (feature `jobs`) | `run_worker(pool, handlers, config, stop)`, `trait Handler`, `WorkerConfig` |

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

### Query assertions

Four one-line helpers in `anchor::testing` (feature `testing`, unreleased on `main`) guard against common PostgreSQL
performance regressions in integration tests:

```rust,ignore
use anchor::testing::{
    ForeignKeyException, assert_foreign_keys_indexed, assert_same_query_count,
    assert_time_limits, assert_uses_index,
};

// 1. N+1 guard: same `sqlx::query` count for 3 and 30 rows; prints repeated statements on failure.
assert_same_query_count(3, 30, |n| seed_rows(&db.pool, n), |()| serve_list(&db.pool)).await;

// 2. Every foreign key has a valid, non-partial covering index (named exceptions need a reason).
assert_foreign_keys_indexed(
    &db.pool,
    &[ForeignKeyException::new("events_user_id_fkey", "write-only archive")],
).await;

// 3. `statement_timeout` and `idle_in_transaction_session_timeout` are not 0.
assert_time_limits(&app_pool).await;

// 4. `EXPLAIN` uses an index and reads no whole big table (`BIG_TABLE_ROWS` = 100) on seeded data.
assert_uses_index(&db.pool, "SELECT id FROM items WHERE code = 'item-500'").await;
```

No extra third-party crate is pulled in: `assert_same_query_count` attaches a task-scoped `tracing::Subscriber`
(already a transitive dependency of `sqlx-core`), and the other three read PostgreSQL's catalogue, `pg_settings` and
`EXPLAIN (FORMAT TEXT)` directly. See [WHY.md](https://github.com/evocaslab/anchor/blob/main/WHY.md) for the crates
evaluated.

### Job queue

A queue in the service's own PostgreSQL (feature `jobs`, from `v0.3.0`). A job runs at least once.

1. Add `features = ["jobs"]` to the `anchor` dependency (and add `serde_json = "1"` to your `[dependencies]` if not already present).
2. Copy [`sql/jobs.sql`](sql/jobs.sql) into a new migration of your own (anchor applies nothing) and grant your
   runtime role access to `anchor_jobs` and `anchor_worker_heartbeats` there.
3. Enqueue, in the same transaction as the change that needs the job, and run a worker:

```rust,ignore
use anchor::jobs::{self, Job, JobError};
use anchor::worker::{Handler, HandlerFuture, WorkerConfig, run_worker};

struct SendReport;

impl Handler for SendReport {
    fn kind(&self) -> &'static str { "send_report" }

    fn run<'a>(&'a self, pool: &'a sqlx::PgPool, job: &'a Job) -> HandlerFuture<'a> {
        // Idempotent: a job can run twice. Transient errors are retried, permanent ones are not.
        Box::pin(async move { send(pool, &job.payload).await.map_err(|e| JobError::Transient(e.to_string())) })
    }
}

jobs::enqueue_in(&mut tx, "send_report", &serde_json::json!({ "report_id": 7 }), jobs::DEFAULT_MAX_ATTEMPTS).await?;

let handlers: [Box<dyn Handler>; 1] = [Box::new(SendReport)];
run_worker(&pool, &handlers, &WorkerConfig::new("worker-1"), shutdown_signal()).await?;
```

- A failed try waits a random time up to 5 s, doubling to at most 1 h (`Backoff`); after `max_attempts`, or at once
  for `JobError::Permanent`, the job is `dead`. See it with `list_dead`, put it back with `retry`.
- Call `prune(&pool, days)` from your own schedule to delete old finished jobs and stale heartbeats.
- To add a job only once, give `enqueue_unique` (or `enqueue_unique_in`) a key, such as `"report-7"`: while a job of
  that kind and key is queued or running, its id comes back and nothing is added.
- Put ids in the payload and the key, not personal data or secrets.
- Not included: cron scheduling, a dead-job screen.

## Words

One word can mean two things: what the library means, and what its callers mean.
anchor owns the first; each caller maps it to its own language.

| Word | Inside anchor | In the callers |
| --- | --- | --- |
| schema | the set of migration versions applied to the database (`check_schema` compares versions only) | tables, columns and queries: owned by the caller; anchor only offers the job queue's template |
| migration | an embedded `sqlx` version number, applied or not; down migrations are ignored | the SQL files and their meaning |
| error | `DbError` / `SchemaError`: what went wrong with the database or config | mapped to the caller's own error type and HTTP or CLI answer |
| ready | `is_up`: the server answers within a limit | the service's readiness route, which may add its own checks |
| test database | a throwaway database (`TestDb`, feature `testing`) | a fixture; the caller decides what to seed |
| job | a row of `anchor_jobs`: a kind and a JSON payload to run at least once | a task of the product (a notification, an export); the caller names the kinds |
| lease | the time a claim holds a job before another worker may take it | not a lock on the caller's own rows |
| dead | a job that gets no more tries until `retry` | what the caller alerts on or shows to a person |
| worker | one `run_worker` loop with its own id | a process or task the caller starts and stops |

## Upgrading

1. Change `version` (crates.io) or `tag = "vX.Y.Z"` (git) in the consumer's `Cargo.toml`, run `cargo update -p evocaslab-anchor`.
2. Read [CHANGELOG.md](CHANGELOG.md) between the two tags, the **Migration** lines first.
3. Run the consumer's gate and its compatibility test; if red, stay on the old tag and file an item.

A fix needed in the library is a branch here and a new patch release, never a `[patch]` in the consumer.

## Develop

```bash
bash scripts/setup/setup-just.sh && export PATH="$(uv tool dir --bin):$PATH" && just setup-all   # tools, hooks, setup check
just q-fast      # edit loop
just q-check     # full gate: fmt, clippy -D warnings, doc, tests, cargo-shear, cargo-deny, script checks
just release X.Y.Z        # on a clean main with a green gate: tag vX.Y.Z (add `push` to push it)
```

`just setup-all` ends with `scripts/setup/setup-check.sh`, which fails unless `git` (with global `user.name` and
`user.email`), `uv`, `gh` (logged in via `gh auth login`), `just` (installed by `setup-just.sh` and added to `PATH`
above) and `prek` (plus its pre-commit hook, installed by `just setup-hooks`) are ready. Building and running the gate
also need `rustup` (`cargo`) plus `cargo-deny` and `cargo-shear` via `cargo install --locked`; only `just q-semver` and
a release need `cargo-semver-checks` (see [Needs](#needs) for the full list).

The public API is the exported items, the cargo features and the config keys. `just q-semver` checks it against the
last tag with `cargo-semver-checks`; `just release` runs it too. `just release` also refuses while the latest finished
CI run of a workflow on `main` (`check`, `nightly`) is red (`scripts/release/check-ci.sh`, needs `gh` logged in and
`jq`); when `gh` cannot be read it refuses too, unless `ANCHOR_RELEASE_SKIP_CI_CHECK=1` is set. Tags are never moved or
deleted.

CI: `.github/workflows/check.yml` runs `just q-check` on every push to `main` and every pull request;
`.github/workflows/nightly.yml` runs it once a day, then scans the whole history for secrets;
`.github/workflows/msrv.yml` builds the library on its `rust-version` when a manifest or the lockfile changes, and weekly;
`.github/workflows/release.yml` calls the org's reusable
[rust-lib-release](https://github.com/evocaslab/.github#release-kit) workflow: for a `v*` tag it runs fmt, clippy and
the tests (against a throwaway PostgreSQL), publishes the crate to crates.io from the environment `crates-io` while the
repo variable `PUBLISH_CRATES` is `true` (the secret `CARGO_REGISTRY_TOKEN` while it exists, trusted publishing
otherwise), then creates the GitHub release. For an existing tag:
`gh workflow run release.yml --ref vX.Y.Z`.
Who uses the library for what: [docs/use-cases.md](docs/use-cases.md); what it does for them:
[docs/user-stories.md](docs/user-stories.md). How it is built: [ARCHITECTURE.md](ARCHITECTURE.md). Name and look:
[docs/brand.md](docs/brand.md), with the values in [brand/brand.yaml](brand/brand.yaml).

crates.io shows [README.registry.md](README.registry.md), a generated copy of this file with absolute links. After a
README or version change run `dossier readme --write` (the git install block above), then `dossier registry --write`
(the `dossier` hooks fail while either is stale).

## Use with AI agents

The repo ships one agent skill, [skills/anchor/SKILL.md](skills/anchor/SKILL.md): how an agent adds anchor to a Rust
service and uses the pool, schema check, readiness probe and test databases. It runs no scripts and fetches nothing.
Copy the `skills/anchor` folder into your agent's skills directory (for Claude Code, `.claude/skills/`) to use it. This
repo's own rules for agents are in [AGENTS.md](AGENTS.md).

## How this is built

Most of this code and documentation is written by AI coding agents (Claude Code and others) under the maintainer's
direction. Changes pass the repository's automated checks before they land: tests, lints, secret and dependency scans.
Not every line is reviewed by a person. The working rules are in [AGENTS.md](AGENTS.md).

## Security

Report a vulnerability privately, as [SECURITY.md](SECURITY.md) says. The gate runs `cargo deny` over the
dependencies.

## License

Either of the Apache License 2.0 ([LICENSE-APACHE](LICENSE-APACHE)) or the MIT license ([LICENSE-MIT](LICENSE-MIT)),
at your option (SPDX `MIT OR Apache-2.0`). Documentation: CC BY 4.0. The name is not licensed; see
[TRADEMARKS.md](TRADEMARKS.md). Contributions need a DCO sign-off: [CONTRIBUTING.md](CONTRIBUTING.md).

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as
defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

## Needs

Generated from `needs.yaml` (`needs render`).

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
| `jq` (tool) | release | required | scripts/release/check-ci.sh reads the CI runs of main that gh prints |
| `claude` (tool) | develop | optional | Claude Code is the agent that works in this repo |
| `docker` (tool) | develop, test, ci (db-tests) | optional | the database tests start a throwaway Postgres (scripts/quality/with-postgres.sh) |
| `docker-daemon` (service) | develop, test, ci (db-tests) | optional | the database tests run against a real Postgres 18 in a container |
| `ANCHOR_TEST_DATABASE_URL` (env) | develop, test (db-tests) | optional | reuse a running Postgres (a CI service container or a dev server) for the database tests |
| `crates.io,static.crates.io,github.com,registry-1.docker.io` (network) | develop, test, ci, release | required | the first build fetches crates and the advisory db; releases push a tag |
<!-- needs:end -->
