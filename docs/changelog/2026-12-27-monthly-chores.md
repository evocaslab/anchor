# claude/monthly-chores: monthly upgrades and the October fold

- Lock and floors: ruff 0.17.8, ty 1.5.0, typer 0.29.5, markdown-it-py 4.4.0 (7-day cooldown).
- Hook revisions (`prek autoupdate --cooldown-days 7`): uv-pre-commit 0.14.0, shellcheck-py v0.12.0.1,
  reuse-tool v6.3.0, ruff-pre-commit v0.17.8. The `evocaslab` hooks are left as pinned: autoupdate picks their
  `archive/superseded/*` tags.
- The October entries are folded into `2026-10-archive.md`.
- Skipped: the machine-wide part of `just setup-upgrade` (uv and uv tools), which changes every repo on the machine.
