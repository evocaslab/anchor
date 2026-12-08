# fix/dev-flow-proof: a nightly, and a release gate that reads as one

- New `.github/workflows/nightly.yml` (T4): daily `just q-check` and `just q-secrets` on `main`.
- `scripts/release/release.sh` asks for the recorded gate pass with `just q-passed` (the same check as before).
- Closes HQ's `B-261208-dev-flow-proof-anchor` lines `t4` and `release`.
- Tests: `just q-check`.
