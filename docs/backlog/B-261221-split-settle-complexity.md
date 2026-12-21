---
id: B-261221-split-settle-complexity
status: idea
requested: 2026-12-21
area: tooling
---

# Smell: `settle` has cognitive complexity 34 (limit 25)

Found by the one-time smell scan of
the refactoring-and-smells practice, smell-to-rule table
(`clippy::cognitive_complexity`, `src/worker.rs:188`). Not refactored in the scan slice.

## Progress

Do it together with `B-261221-split-run-worker-complexity`. First a characterization test for each `Outcome`
(complete, fail with retry, fail to dead, release, lost lease) against a throwaway database, green on the current code;
then split per outcome. No public API change.

Scan result for the rest: no `too_many_lines`, `too_many_arguments`, `fn_params_excessive_bools`,
`large_enum_variant` or `type_complexity` finding (clippy 1.99, all targets and features).
