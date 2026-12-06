# chore/cargo-shear: the gate fails on an unused dependency

- `cargo shear --deny-warnings` is a gate stage, a pre-push hook and a `needs.yaml` tool; CI installs it next to
  cargo-deny. The crate had nothing unused.
- Tests: the gate with an injected unused dependency fails, `just q-check` on the clean tree passes.
