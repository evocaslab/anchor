# anchor

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/generated/wordmark-dark.svg">
  <img alt="anchor logo" src="brand/generated/wordmark.svg" height="56">
</picture>

<!-- dossier:readme-badges:start -->

[![CI](https://github.com/evocaslab/anchor/actions/workflows/check.yml/badge.svg)](https://github.com/evocaslab/anchor/actions/workflows/check.yml) [![Release](https://img.shields.io/github/v/tag/evocaslab/anchor?sort=semver&label=release)](https://github.com/evocaslab/anchor/tags) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/evocaslab/anchor/blob/HEAD/LICENSE) ![MSRV 1.94](https://img.shields.io/badge/MSRV-1.94-blue)

<!-- dossier:readme-badges:end -->

anchor is a Rust library for services that keep data in PostgreSQL through [sqlx](https://github.com/launchbadge/sqlx):
pool, schema check, readiness probe, test databases and a job queue. It writes none of your tables or queries.

Status: beta. While the version is `0.x`, a minor version may break the API; [CHANGELOG.md](CHANGELOG.md) marks such a
change with a **Migration** line.

## Install 📦

The package is `evocaslab-anchor`; the alias keeps `use anchor::...` in your code. From
[crates.io](https://crates.io/crates/evocaslab-anchor) (versions from 0.3.0):

```toml
[dependencies]
anchor = { version = "0.3.0", package = "evocaslab-anchor" }
sqlx = { version = "0.9.0", default-features = false, features = ["runtime-tokio", "postgres", "migrate", "macros"] }

[dev-dependencies]
anchor = { version = "0.3.0", package = "evocaslab-anchor", features = ["testing"] }
```

Or a git dependency pinned to a tag, never a branch:

<!-- dossier:readme-install:start -->

```toml
[dependencies]
anchor = { package = "evocaslab-anchor", git = "https://github.com/evocaslab/anchor", tag = "v0.3.0" }
```

<!-- dossier:readme-install:end -->

## Use 🚀

```rust
use std::time::Duration;
use anchor::{PoolConfig, SchemaError};
use sqlx::migrate::Migrator;

static MIGRATOR: Migrator = sqlx::migrate!("./tests/migrations");

async fn run(url: &str) -> Result<(), Box<dyn std::error::Error>> {
    let config = PoolConfig::new(10, Duration::from_secs(5))
        .with_session_timeouts(Duration::from_secs(30), Duration::from_secs(60));
    let pool = anchor::connect(url, &config).await?;
    match anchor::check_schema(&pool, &MIGRATOR).await {
        Ok(()) => {}
        Err(SchemaError::Behind { applied, expected }) => eprintln!("run migrate: {applied} < {expected}"),
        Err(other) => return Err(other.into()),
    }
    // readiness: keel::health::Check::new("database", anchor::is_up(&pool, Duration::from_secs(2)).await)
    Ok(())
}
```

## Docs 📚

- [API on docs.rs](https://docs.rs/evocaslab-anchor): every public item
- [Usage](docs/usage.md): modules, test databases, job queue, words, upgrading
- [Why anchor](WHY.md): when not to use it, and what else does the job
- [Development](docs/development.md): tools, gate, release, CI
- [Needs](docs/needs.md): what to install to work on it
- [Architecture](ARCHITECTURE.md), [dev flow](docs/architecture/dev-flow/): how it is built and landed
- [Use cases](docs/use-cases.md), [user stories](docs/user-stories.md): who uses it for what
- [Decisions](docs/decisions/): reasons behind the design
- [Brand](docs/brand.md): name and look
- [All docs](docs/README.md): chores, runbook, incidents, landed changes
- [CHANGELOG.md](CHANGELOG.md): what changed in each release
- [SECURITY.md](SECURITY.md): how to report a vulnerability privately

## Use with AI agents 🤖

Copy [`skills/anchor`](skills/anchor/SKILL.md) into your agent's skills directory (for Claude Code,
`.claude/skills/`). It runs no scripts and fetches nothing. This repo's rules for agents: [AGENTS.md](AGENTS.md).

## How this is built

Most of this code and documentation is written by AI coding agents under the maintainer's direction. Changes pass the
repository's automated checks before they land. Not every line is reviewed by a person.

## License 📄

[Apache 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option. Documentation: CC BY 4.0. The name is not licensed
([TRADEMARKS.md](TRADEMARKS.md)). Contributions: [CONTRIBUTING.md](CONTRIBUTING.md). Part of
[evocaslab](https://github.com/evocaslab).
