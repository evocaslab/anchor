# 2026-10 changelog archive

## docs/maintainer-questions (2026-10-24)

### Changed

- Questions for the maintainer are GitHub issues with the label `maintainer-question`, not `docs/QUESTIONS.md`
  (removed): `scripts/docs/questions.sh` (copied from HQ), `just docs-questions` and `just docs-questions-ask`.
  Reasoning: the org's `maintainer-questions` practice.

### Tests

`just q-check`.

## Practices from HQ: docs system, setup and claude modules, hook parity (2026-10-24)

Branch `feat/practices-sync`.

- Docs: `docs/backlog/` (one file per item, `just docs-backlog`, a prek check), `docs/CHORES.md`,
  `docs/changelog/`, `docs/decisions/`, `docs/QUESTIONS.md` (questions instead of stopping).
- `just setup-*` (`scripts/setup/`): just with shell completion, environment and git hooks, shortcuts, a read-only
  check, upgrades, `setup-uv-bump`.
- `just cc-*` (`scripts/claude/`): Claude Code sessions in tmux, Remote Control autostart per project.
- Hooks: markdownlint, shebang/executable checks, shellcheck bump, the same set as HQ.
- AGENTS.md: a "Read when" table linking HQ practices, the backlog rule, Conventional Commits, the recipe table.
- Checks: `just q-check`.

## docs/worktree-add-flag (2026-10-24)

### Changed

- AGENTS.md "Git flow": `git worktree add -b <branch> …`; `--branch` is not a `git worktree add` option and fails.
  Same fix as in the org's `git-worktrees-and-autoland` practice.

### Tests

`just q-check`.

## Type-hatch guard in the gate (`feat/gate-guards`) (2026-10-25)

Ported from another evocaslab app (HQ backlog item B-261024-template-gate-guards), simplified for a Python-only template.

### Changed

- `scripts/quality/check_type_hatches.py` (uv script): fails on a `typing.cast`, `# type: ignore` or
  `# pyright: ignore` without a reason comment on its line or within the three lines above. Default roots
  `packages` and `scripts`; `.venv`, `.worktrees` and `node_modules` are skipped.
- `scripts/quality/gate.sh`: new `type-hatches` stage after `check-ruff`, in both the fast and the full gate.
- `just q-type-hatches` runs it alone; `just q-lint` runs it after the unsafe ruff fixes.
- `pyproject.toml`: pytest also collects `tests/` (tests of the repo scripts); AGENTS.md and README name the stage.
- AGENTS.md lists the opt-ins that were not ported: the heavy-check lock (`heavy-lock.sh`, `q-lock`,
  `GATE_PRIORITY=land`) and a `FLAKY_TESTS.md` table; both only pay off with a slow suite or browser e2e.

### Tests

`tests/test_check_type_hatches.py` runs the script as a subprocess: hatches with and without a reason, the
look-back limit, directory walking with `.venv` skipped, and the repo itself being clean. `just q-check`.

### Skipped

TypeScript casts (no frontend in the template), the docs-only pass carry-over, coverage history and gate
timings of a larger app: more than a template needs on day one.

## `questions.sh wait` and the "Asked from" footer (`chore/questions-wait`) (2026-10-25)

Copied from HQ (`scripts/docs/questions.sh`), HQ backlog item B-261024-share-questions-wait.

### Changed

- `scripts/docs/questions.sh wait [minutes]`: polls every 60 s until an open question of this repo gets a new
  comment (exit 0, prints the answer) or the time is up (default 30 min, exit 1). Run it in the background when
  nothing else is pickable; rule in
  the org's `maintainer-questions` practice.
- `questions.sh ask` appends `Asked from: tmux session <name> on <host>` to the issue body, for a later notifier.
- AGENTS.md names `wait` next to the other `docs-` commands.

### Tests

`just q-check`.

## docs/practice-stubs (2026-10-26)

- Added `docs/runbook.md` (stub) and `docs/incidents/` (README with a note template).
- Added `just release-check` (`just/release.just`, `scripts/release/check.sh`): tag equals the pyproject version,
  clean tree on `main`, tag not taken.
- Added an "Operations" section to AGENTS.md: short rules linking HQ's observability-and-incidents,
  backup-and-restore and releases-and-versions pages.
- Closes HQ backlog item B-261025-repo-template-new-practices.

## chore/agent-rules (2026-10-31)

- `just q-landed <commit>...` (`scripts/quality/landed-check.sh`, ported from another evocaslab app, default branch read from
  `origin/HEAD`): is the commit on origin's default branch, is the primary checkout clean and level.
- `docs/agents/subagents.md`: the brief footer for agents that land work and the local model tier; linked from AGENTS.md.
