# feat/jobs-queue

## What changed

- New optional feature `jobs`: `anchor::jobs` (the queue), `anchor::worker` (the loop) and the table template
  `sql/jobs.sql`. Decisions: [D-261206-job-queue-tables](../decisions/D-261206-job-queue-tables.md).
- Closes HQ item `B-261127-anchor-jobs-queue`.

## Tests

- `tests/jobs.rs` against a throwaway PostgreSQL: two workers never run one job, an expired lease hands it over, the
  last failure makes it dead, retry brings it back, and the worker's lease renewal and stop.
- Backoff: examples in `tests/practices.rs`, properties in `tests/properties.rs`.
- `tests/architecture.rs` now lets `src/jobs.rs` run queries besides `src/migrations.rs`.

## Skipped

- Cron scheduling, a dead-job screen and moving a service onto the queue.
- A dedupe key on enqueue.
