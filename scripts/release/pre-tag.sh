#!/usr/bin/env bash
# Before tagging: cargo-semver-checks against the previous release tag catches an accidental API break
# (HQ practices/shared-libraries.md). The first release has no baseline and is skipped.
# Usage: scripts/release/pre-tag.sh <version>
set -euo pipefail

[[ -n "${1:-}" ]] || {
    echo "Usage: $0 <version>" >&2
    exit 2
}
previous="$(git tag --list 'v*' --sort=-v:refname | head -n 1)"
if [[ -z "${previous}" ]]; then
    echo "semver-checks: no previous tag, nothing to compare (first release)"
    exit 0
fi
command -v cargo-semver-checks >/dev/null || {
    echo "semver-checks: cargo-semver-checks missing; install with: cargo install --locked cargo-semver-checks" >&2
    exit 1
}

# The [package] name of the manifest on stdin.
package_name() {
    sed -n '/^\[package\]/,/^\[[a-oq-z]/s/^name = "\(.*\)"$/\1/p'
}

current="$(package_name <Cargo.toml)"
old_manifest="$(git show "${previous}:Cargo.toml")"
old="$(printf '%s\n' "${old_manifest}" | package_name)"
if [[ "${old}" == "${current}" ]]; then
    cargo semver-checks --baseline-rev "${previous}"
    exit 0
fi
# The package was renamed since the tag, so cargo-semver-checks cannot find the baseline by name. Compare against a
# temporary copy of the tag whose manifest has the new name, the library name of today and no dev-dependencies.
lib="$(sed -n '/^\[lib\]/,/^\[[a-km-z]/s/^name = "\(.*\)"$/\1/p' Cargo.toml)"
baseline="$(mktemp -d)"
trap 'rm -rf "${baseline}"' EXIT
git archive "${previous}" | tar -x -C "${baseline}"
printf '%s\n' "${old_manifest}" |
    awk -v old="${old}" -v new="${current}" -v lib="${lib:-${old}}" '
        /^\[/ { section = $0 }
        section == "[package]" && $0 == "name = \"" old "\"" { print "name = \"" new "\""; next }
        section == "[dev-dependencies]" { next }
        { print }
        END { print "\n[lib]\nname = \"" lib "\"" }
    ' >"${baseline}/Cargo.toml"
echo "semver-checks: ${previous} named the package ${old}; comparing a renamed copy with ${current}"
cargo semver-checks --baseline-root "${baseline}"
