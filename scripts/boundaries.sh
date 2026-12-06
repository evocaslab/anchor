#!/usr/bin/env bash
# Check the module boundaries of ARCHITECTURE.md without a build (the same rules as tests/architecture.rs).
#
# Usage: scripts/boundaries.sh
#
#   layers   error knows no other module; pool knows only error; migrations never uses pool or testing
#   queries  only src/migrations.rs and src/jobs.rs run sqlx queries
#   testing  the test helpers sit behind the `testing` feature, off by default
#
# One line per problem, then exit 1; prints "ok: ..." and exits 0 when clean. Run by `dossier check` (boundaries in
# dossier.yaml). No network, no build: text matching over the sources and the manifest.
set -euo pipefail

cd "$(dirname "$0")/.."
problems=0

# Code lines of a source file (line and doc comments dropped).
code() {
    grep -vE '^[[:space:]]*//' "src/$1" || true
}

forbid() {
    local file="$1" module
    shift
    for module in "$@"; do
        if code "${file}" | grep -q "crate::${module}"; then
            echo "layers: src/${file} uses crate::${module}"
            problems=$((problems + 1))
        fi
    done
}

forbid error.rs pool migrations testing
forbid pool.rs migrations testing
forbid migrations.rs pool testing

for file in src/*.rs; do
    name="${file#src/}"
    [[ "${name}" = "migrations.rs" || "${name}" = "jobs.rs" ]] && continue
    if code "${name}" | grep -q 'sqlx::query'; then
        echo "queries: src/${name} runs sqlx queries; only src/migrations.rs and src/jobs.rs may"
        problems=$((problems + 1))
    fi
done

if ! code lib.rs | grep -A1 -F '#[cfg(feature = "testing")]' | grep -qF 'pub mod testing;'; then
    echo "testing: src/lib.rs must gate \`pub mod testing\` behind the testing feature"
    problems=$((problems + 1))
fi
if ! grep -qE '^default = \[\]' Cargo.toml; then
    echo "testing: Cargo.toml turns a feature on by default"
    problems=$((problems + 1))
fi

if [[ "${problems}" -gt 0 ]]; then
    echo "${problems} boundary problem(s)" >&2
    exit 1
fi
echo "ok: modules depend only downwards, only migrations and jobs run queries, testing is an off-by-default feature"
