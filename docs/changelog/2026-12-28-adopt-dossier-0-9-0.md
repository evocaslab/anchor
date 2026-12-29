# claude/fill-261228-adopt-dossier-0-9-0: dossier 0.9.0

- The `dossier` hook is pinned to v0.9.0 (was v0.8.2). The CLI is now a Rust binary with the same output; the hook's
  first install compiles it, so it takes longer once.
- Tests: `prek run dossier dossier-registry`, `dossier check`; `just q-check` on hosted CI.
