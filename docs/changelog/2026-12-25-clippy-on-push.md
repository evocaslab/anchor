# fix/clippy-to-push: clippy runs on push, not on every commit

- Changed: the `cargo-clippy` hook moved from the commit stage to the pre-push stage. The gate (`just q-check`) and CI
  run clippy as before.
- Why: the first commit in a new worktree built every dependency cold (17 to 28 s), so the commit tier's p90 was twice
  its 15 s budget (HQ `B-261208-dev-flow-proof-anchor`).
