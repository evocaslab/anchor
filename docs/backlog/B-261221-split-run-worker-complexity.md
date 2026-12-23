---
id: B-261221-split-run-worker-complexity
status: todo
requested: 2026-12-21
area: tooling
size: s
---

# Smell: `run_worker` has cognitive complexity 51 (limit 25)

Found by the one-time smell scan of the refactoring-and-smells practice, smell-to-rule table
(`clippy::cognitive_complexity`, `src/worker.rs:93`). The repo does not enable this lint, so this is a readability
change, not a gate failure. The number 51 is the scan's; it was not re-measured.

## Premise (research pass 2026-12-23, read on origin/main)

`run_worker` still holds setup, the stop check, the claim, the idle wait and the handler run in one loop. `keep_lease`,
`settle` and `beat_logged` are already separate. `tests/jobs.rs` covers lease renewal with completion, release after
the grace period and the refused configs through `run_worker`; it has no run of it with a failing handler, a lost lease
or a stop while idle.

## Plan

1. Add those three characterization tests, green on the current code.
2. Extract `claim_logged`, `wait_idle` (returns whether stop fired) and `run_one` (handler, drain, lease; returns the
   `Outcome` and sets the stopping flag) as private functions.
3. Keep the `biased` select order: a due stop is seen before a claim, and the handler is polled beside the lease.

No public API change, no new dependency.

## Done when

- [ ] The three tests above exist in `tests/jobs.rs` and pass before and after the split, unchanged by it.
- [ ] `cargo clippy --all-features -- -W clippy::cognitive_complexity` reports nothing for `src/worker.rs`.
