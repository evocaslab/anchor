# Development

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
a release need `cargo-semver-checks` (see [needs](needs.md) for the full list).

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
Who uses the library for what: [docs/use-cases.md](use-cases.md); what it does for them:
[docs/user-stories.md](user-stories.md). How it is built: [ARCHITECTURE.md](../ARCHITECTURE.md). Name and look:
[docs/brand.md](brand.md), with the values in [brand/brand.yaml](../brand/brand.yaml).

crates.io shows [README.registry.md](../README.registry.md), a generated copy of this file with absolute links. After a
README or version change run `dossier readme --write` (the git install block above), then `dossier registry --write`
(the `dossier` hooks fail while either is stale).

The gate runs `cargo deny` over the dependencies.
