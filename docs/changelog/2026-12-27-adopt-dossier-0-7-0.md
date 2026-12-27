# claude/fill-261227-adopt-dossier-0-7-0: dossier 0.7.0

- The `dossier` hook is pinned to v0.7.0 (was v0.5.0).
- The README's git install line is a generated `readme-install` block (`dossier readme --write`), checked by a new
  `dossier readme-current` hook, so its tag follows `Cargo.toml`.
- Tests: `dossier check`, `just q-check`.
