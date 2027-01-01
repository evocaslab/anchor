# Instructions for AI agents

Keep `ARCHITECTURE.md` current: a change that adds or removes a container, store, external system or state updates it
and its "Reviewed against the code on" date in the same commit.

Keep this project simple, readable and easy to extend. Prefer the smallest change that solves
the task; do not refactor outside its scope unless asked.

General practices (Python style, typing, data, errors and logging, CLI/GUI, tests, subagents)
live in HQ's `practices/`. `HQ practices/<page>.md` below means that page there.
This file holds only what is specific to this repo; it wins where the two differ.

- The README is the front door: it starts with how to run the repo and is updated in the same commit as any change to a command, recipe, config key, check or layout; run its Quick start once before landing (HQ `practices/docs-match-code.md#the-readme-is-the-front-door`).

## Read when

| Task | Read |
| --- | --- |
| Branching, landing | "Git flow" below; HQ `practices/git-worktrees-and-autoland.md` |
| Checks, the gate | HQ `practices/quality-gate.md`, `practices/lint-strictness.md` |
| Writing Python (repo scripts only), tests | HQ `practices/python-style.md`, `practices/testing.md` |
| Dependencies, `just` recipes, scripts | HQ `practices/tooling-and-deps.md`, `practices/just-task-runner.md` |
| Architecture page, diagrams | `ARCHITECTURE.md`; HQ `practices/architecture-diagrams.md` |
| Backlog, chores, changelog, decisions | "Tasks live in HQ" below; [docs/README.md](docs/README.md) |
| Delegating to subagents or the local model | [docs/agents/subagents.md](docs/agents/subagents.md) |
| Long unattended sessions (`/autopilot`) | HQ `practices/autonomous-sessions.md` |
| Running a service: health, logs, incidents, data, releases | "Operations" below |
| Setting up a machine | `just setup-all`; HQ `practices/dev-environment.md` |

## Workflow

1. Never edit on `main`: work in a branch inside a worktree (below). Read-only questions need no branch.
2. Read the relevant code and tests before editing.
3. Make the narrowest change, with tests for changed behavior.
4. Every request not finished in the same session, and every follow-up you leave for later, becomes an item in
   HQ's backlog at once ("Tasks live in HQ" below).
   Questions for the maintainer are GitHub issues with the label `maintainer-question`
   (`gh issue create --label maintainer-question`); do not stop for them (take the safe, reversible option meanwhile
   and say so in the question). Rules: the HQ practice "maintainer-questions".
   A step only the maintainer can do (deploy, publish, login) is an issue with the label `manual-action`, never only
   a line in chat.
5. `just q-fast` while editing; the full gate (`just q-check`) runs on hosted CI ("Development flow" below), and the
   work is done when its `gate` job passed.
6. Land (below) and report what landed and which checks ran.

## Tasks live in HQ

This repo keeps no `docs/backlog/` item files: its tasks live in HQ's backlog. Pick, claim, note, file and close them
with the `hq` MCP (`backlog_next`, `backlog_file`, `backlog_done`) or `hq backlog`; the `no-backlog-files` hook refuses
an item file. The reasons: the HQ practice "tasks-in-hq".

## Code rules

- Checks run in their strictest mode. The crate (`src/`, `tests/*.rs`, `examples/`) is checked by the cargo hooks of
  `.pre-commit-config.yaml` and the gate (`scripts/quality/gate-extra.sh`): `cargo fmt --all --check`,
  `cargo clippy --all-targets --all-features --locked -- -D warnings`, `cargo doc` with `-D warnings`,
  `cargo test --all-features --locked` (against a throwaway PostgreSQL), `cargo shear --deny-warnings` (unused
  dependencies) and `cargo deny check`. The repo scripts
  (`scripts/`, `tests/*.py`) keep the Python tooling (ruff `ALL`, basedpyright `all` + `failOnWarnings`, pytest strict
  options, shellcheck `enable=all`). Fix, don't silence: fix the code, then make the types stricter, then restructure;
  only then suppress one line with a rule code and a reason, or turn a rule off in config with a commented reason.
  Never a bare `#[allow]`, `# noqa` or `# type: ignore`, a `cast`, a skipped test, a lowered threshold,
  `continue-on-error` or `|| true` on a check. Details:
  HQ `practices/lint-strictness.md`.
- Dependencies resolve with a 7-day cooldown (`[tool.uv] exclude-newer = "7 days"`); an urgent fix gets
  `exclude-newer-package` after reading its advisory. Never commit a secret: the gitleaks hook stops it, a real hit
  is rotated. Details: HQ `practices/supply-chain-security.md`.
- __Needs__: `needs.yaml` states what the repo needs per context (tools, packages, services, display, env names,
  network); add a new need in the same commit that introduces it, then `needs lint` and `render` (the table in
  `docs/needs.md` is generated). Never copy a pinned version into it. Details: HQ
  `practices/needs-by-context.md`.

- To find HQ practices or backlog items, call the `hq` MCP tools first (`practices_for`, `practices_get`, `practices_search`, `backlog_list`, `backlog_get`; load them with ToolSearch `hq`); fall back to the HQ checkout's files and `just` when the server is not connected. Reasoning: HQ `practices/agent-instructions.md#use-the-mcp-for-practices-and-tasks`.

- Change repo files with the Edit and Write tools, never `cat >`, `sed -i` or a heredoc through Bash: the command guard
  denies them and every denial costs a turn. For a change in many files, Write a script and run it. Reasons:
  HQ `practices/agent-instructions.md`.
- Conformance: edit-rule-present, dev-flow
- Development flow: this repo follows HQ `practices/dev-flow.md`
  (kind: shared library; tiers T0 to T4, release by tag `vX.Y.Z`); its path is the Atlas model
  `docs/architecture/dev-flow/`.
- This repo is public, so the heavy gate runs on hosted CI, not on the machine (HQ
  `practices/gate-tiers.md#public-repos-gate-on-hosted-ci`); HQ's command guard refuses a local `just q-check` or
  `q-gate-bg`.
- T0 commit: the `prek` commit hooks (nothing that compiles). T1 push: the push hooks CI does not run, advisory.
  T2 landing: `hq repos-ship evocaslab/anchor <branch>` opens a pull request and merges it once the required job `gate`
  (`just q-check` in `check.yml`) passed; read a failure with `gh run view --log-failed`. T3 after merge: `check.yml`
  on `main`. T4 nightly: `.github/workflows/nightly.yml` (the gate and a whole-history secret scan, daily). A red T3 or T4 blocks a deploy and a release tag, never a landing.
- A refusal at commit or landing is fixed at its cause on the branch, then run again. Never `--no-verify` or `SKIP=`,
  never a hand-written push to main; a weakened gate needs a `Gate-change:` line.
- WIP is committed and pushed to the work branch too. An unlanded or WIP branch merges `origin/main` first, then
  continues, and lands only by the dev flow.

## Gate integrity

- Never weaken a gate to get green: no skipped, `xfail`ed or deleted tests, removed assertions, raised timeouts,
  `--no-verify`, or bare suppressions, unless the commit carries a `Gate-change: <reason>` line.
  HQ `practices/review-lenses.md`.
- Run `just q-integrity` on the branch before landing.
- The command guard hook (blocks `rm -rf ~`, force-push to main, `--no-verify`) is user-level in `~/.claude`; nothing
  to do per repo. HQ `practices/agent-security.md#command-guard`.

## Commands

- `just`: list every recipe.
- `just q-fast`: fixers, cargo fmt and clippy, ruff checks on the scripts, `ty` on changed files.
- `just q-check`: full gate (fixers, the cargo stages fmt, clippy, doc, test and deny, then the script checks: ruff,
  type hatches, basedpyright, pytest); logs in `.quality/logs/`; on a clean tree it records a pass that
  `just q-passed` checks.
- `just q-type-hatches` (a gate stage, `scripts/quality/check_type_hatches.py`): fails on a `cast`,
  `# type: ignore` or `# pyright: ignore` without a reason comment on its line or just above.
- `just q-architecture` (a gate stage, `scripts/docs/check_architecture.py`): `ARCHITECTURE.md` has its review date,
  `accTitle`/`accDescr` on every diagram and only the palette's colours.
- `just q-lint`: ruff with unsafe fixes, then the type-hatch check; review `git diff` after it.
- `just q-integrity`: flag a branch diff that weakens a gate unless a commit has a `Gate-change:` line.
- `just q-secrets`: gitleaks over the whole history (the commit hook scans staged changes); a real hit is
  rotated, never allowlisted.
- `just git-cleanup`: delete agent branches already merged into `origin/main`.
- `just setup-all`: set up a machine (just + completion, uv environment + git hooks, repo shortcut), then
  `just setup-check` (read-only report). `just setup-upgrade`: uv, uv tools, hook revisions.
- markdownlint (a prek hook) needs Node.js on PATH.

Opt in later, once the suite takes minutes or there is browser e2e (not shipped here, the reasoning is in
HQ `practices/quality-gate.md`): a heavy-check lock so
parallel agent sessions run one full suite per machine (`heavy-lock.sh`, `q-lock`, `GATE_PRIORITY=land` for a
landing run), and a flaky-tests table for tests that pass on retry
(HQ `practices/testing.md#flaky_tests-doc`).

## Git flow

```bash
git fetch origin
git worktree add -b <type>/<short-name> .claude/worktrees/<short-name> origin/main
```

- Commits are Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:`, `refactor:`, `test:`).
- Branches: `feat/…`, `fix/…`, `chore/…`, `docs/…`. Worktrees stay in `.claude/worktrees/` (gitignored).
- Push every commit right away; work in progress goes to the work branch only. Never leave `main` ahead of
  `origin/main`.
- Land when the gate is green, only by the T2 step of the development flow, which merges `origin/main` first and
  gates the merged tree; then remove the worktree and run `just git-cleanup`.
- Do not land, and ask instead, when the user wants to review first or asked for a PR, the gate
  fails, a merge conflict was not trivial, or the change is hard to undo (data, secrets, CI, deploy).

## Layout

- Single Rust crate: `Cargo.toml`, `src/` (library modules), `sql/` (queue table template), and `tests/*.rs`
  (`tests/practices.rs`, `tests/architecture.rs`, `tests/properties.rs`, `tests/database.rs`, `tests/jobs.rs`, plus
  `tests/migrations/` and `tests/migrations_prefixed/` fixtures). The root `pyproject.toml` holds only the tooling for repo scripts (`scripts/` and
  `tests/*.py`), with no Python packages.
- `justfile` imports one module per area from `just/<module>.just`; recipes are `<prefix>-<action>`
  with a one-line comment above. Longer shell goes to `scripts/<module>/`.

| Prefix | Group | Module | Area |
| --- | --- | --- | --- |
| `q-` | `quality` | `quality.just` | lint, types, tests, the gate |
| `git-` | `git` | `git.just` | branch and worktree housekeeping |
| `setup-` | `setup` | `setup.just` | machine setup, check, upgrade, uv pins |
| `release-` | `release` | `release.just` | release checks before tagging |
| `dev-`, `q-semver`, `release` | `dev`, `quality`, `release` | `library.just` | crate build, semver check and release |

A new area gets a new module, prefix and group, an `import` in `justfile`, and a row here. Scripts are
bash 3.2 compatible (`set -euo pipefail`, usage header, executable bit); Python helpers are uv scripts
(`#!/usr/bin/env -S uv run --script`, PEP 723), never bare `python3`.

## Operations

Rules for a repo that runs a service or keeps data; mark a rule "n/a" in the repo's own file when it does not
apply yet. Start from the stubs `docs/runbook.md` and `docs/incidents/`.

- Observability and incidents (HQ `practices/observability-and-incidents.md`),
  once a service runs unattended: liveness and readiness routes, structured logs without secrets, an external check
  that tells the maintainer; keep `docs/runbook.md` current in the same branch as any change to a failure mode;
  after an incident write `docs/incidents/I-YYMMDD-<slug>.md` and turn each follow-up into a backlog item.
- Backup and restore (HQ `practices/backup-and-restore.md`), once
  the repo keeps data: inventory, RPO and RTO in the runbook; a scheduled, verified backup with a copy off the host
  (SQLite: online backup API, never `cp` a live database); a restore drill before the repo counts as done and then
  quarterly (a row in `docs/CHORES.md`).
- Releases and versions (HQ `practices/releases-and-versions.md`):
  cut from a green `main` by a recipe, never by hand; `just release-check` (`scripts/release/check.sh`) fails when
  the tag differs from the pyproject version, the tree is dirty or the tag exists (point it at the released
  package's pyproject); SemVer for packages; release notes from `docs/changelog/`; publishing and promoting to
  production are the maintainer's steps; a service keeps the previous release and pre-migration backup for rollback.

## Library

This repo is a shared Rust library (variant `rust-crate` of the template; rules:
HQ `practices/shared-libraries.md`). Where it differs
from the text above, this section wins.

- The uv/Python part (`scripts/`, `tests/`) is repo tooling only; the code is the crate (`src/`, `tests/`, `examples/`).
- Every public item has docs (`#![deny(missing_docs)]`); every practice the library promises has a test in
  `tests/practices.rs`. Changing a practice test is a behavior change for all consumers: CHANGELOG entry.
- A breaking change is a major version (minor while `0.x`) with a __Migration__ line in `CHANGELOG.md`.
- Releases: only `just release <version>` from a green `main` (tag = `Cargo.toml` version, green latest CI runs of
  `main` through `scripts/release/check-ci.sh`, CHANGELOG section, `cargo-semver-checks`). A red T3 or T4 blocks the
  tag; `ANCHOR_RELEASE_SKIP_CI_CHECK=1` only covers "gh cannot be read", never a red run. Tags are never moved or deleted; a bad release is superseded by the next patch.
- Version stamp: none, on purpose. A library is not a running build: consumers pin a tag or a registry version
  (visible in their `Cargo.lock`), and HQ's `just repos-versions` compares the newest tag with the code.
- Dependencies: `cargo deny check` is a gate stage (`deny.toml`); keep the dependency list short, a library's
  dependencies become every consumer's.
- Refactoring (HQ `practices/refactoring-and-smells.md`):
  no refactor without a characterization test first; a real smell (clippy `too_many_lines`, `cognitive_complexity`,
  `too_many_arguments`, `fn_params_excessive_bools`, or the lens checklist) becomes a backlog item, not an
  unasked change.
- TDD (HQ `practices/tdd.md`): new work names its Done-when lines and a
  test list before code; a new pure public function gets a property test in `tests/properties.rs` (proptest is a
  dev-dependency only).
- Boundaries (HQ `practices/service-boundaries.md`): the
  "Words" section of `docs/usage.md` says what a term means in the library versus in its callers; extend it with a new term, and
  do not split the crate.
- Run the ship as a background job and wait for its notice; never poll CI in a shell loop
  (HQ `practices/prepared-commands.md`).
