# fix/jobs-boundary: the boundary script knows about the job queue

- `scripts/boundaries.sh` lets `src/jobs.rs` run queries, as `ARCHITECTURE.md` and `tests/architecture.rs` already do
  since the job queue; `dossier check` failed on it.
- A changelog note no longer quotes the shell pattern the public-profile scan flags.
- Tests: `dossier check`, `just q-check`.
