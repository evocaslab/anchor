# chore/drop-copied-scripts: the copied HQ scripts are gone

- Removed: the Claude session launchers (`scripts/claude/`, the `cc-` recipes), the file backlog
  (`scripts/docs/backlog.py`, `docs/backlog/`), the question, action and chore scripts and the `docs-` recipes.
- Instead: HQ launches sessions and holds the backlog; questions and actions are labelled GitHub issues (`gh`).
- The `backlog` hook is now `no-backlog-files`, which refuses an item file.
- Closes HQ's `B-261223-drop-copied-scripts-anchor`.
