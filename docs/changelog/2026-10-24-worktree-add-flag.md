# docs/worktree-add-flag

## Changed

- AGENTS.md "Git flow": `git worktree add -b <branch> …`; `--branch` is not a `git worktree add` option and fails.
  Same fix as in the org's `git-worktrees-and-autoland` practice.

## Tests

`just q-check`.
