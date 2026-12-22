---
id: B-261221-split-run-worker-complexity
status: idea
requested: 2026-12-21
area: tooling
---

# Smell: `run_worker` has cognitive complexity 51 (limit 25)

Found by the one-time smell scan of
the refactoring-and-smells practice, smell-to-rule table
(`clippy::cognitive_complexity`, `src/worker.rs:93`). Not refactored in the scan slice.

## Progress

Order of work when picked: (1) a characterization test per branch of the loop in `tests/jobs.rs` (claim, heartbeat,
extend, shutdown, handler panic or error, unknown kind, dead job), written first and green on the current code;
(2) extract steps (claim, run one job, shutdown check) as private functions; (3) the tests stay green and unchanged.
No public API change, no new dependency.
