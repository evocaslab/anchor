# feat/jobs-dedupe-key

## What changed

- `enqueue_unique` and `enqueue_unique_in`: an optional dedupe key, unique per kind among queued and running jobs
  (column `dedupe_key`, partial unique index `anchor_jobs_dedupe`). The Migration line is in the CHANGELOG.
- `retry` leaves a dead job alone while a queued or running job holds its key.
- Closes HQ item `B-261206-anchor-jobs-dedupe-key`.

## Tests

- `tests/jobs.rs`: the same key twice gives one job (queued and running), a new one after the first finished or died,
  kinds apart, concurrent enqueues, a rolled-back transaction.
