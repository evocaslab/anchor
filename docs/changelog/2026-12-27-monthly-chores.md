# claude/monthly-chores: monthly upgrades and the October fold

- Lock and floors: ruff 0.17.8, ty 1.5.0, typer 0.29.5, markdown-it-py 4.4.0 (7-day cooldown).
- Hook revisions (`prek autoupdate --cooldown-days 7`): uv-pre-commit 0.14.0,
  reuse-tool v6.3.0, ruff-pre-commit v0.17.8. The `evocaslab` hooks are left as pinned: autoupdate picks their
  `archive/superseded/*` tags.
- Held: shellcheck-py stays at v0.11.0.1-1. 0.12 reports 30 findings (SC2311, SC2337, SC2338) in 8 scripts that
  come from the repo template; they are to be fixed there once, then copied.
- The October entries are folded into `2026-10-archive.md`.
- Skipped: the machine-wide part of `just setup-upgrade` (uv and uv tools), which changes every repo on the machine.
