#!/usr/bin/env bash
# Release CI check: the latest finished run of every workflow on main must be green (T3 after merge, T4 nightly).
# "A red T3 or T4 blocks a deploy and a release tag, never a landing" (AGENTS.md, HQ practices/gate-tiers.md).
# Usage: scripts/release/check-ci.sh [-h|--help]
# Reads `gh run list --branch main` and takes, per workflow, the newest run that has finished; pull-request runs are
# ignored. Refuses (exit 1) when that run is not success, skipped or neutral, and names the workflow, event and time.
# When the check cannot run (no gh, not logged in, no network, no jq) it refuses too, with the reason, and passes only
# when ANCHOR_RELEASE_SKIP_CI_CHECK=1 is set in the environment; a red run is never overridden. A run still in
# progress is skipped for the older finished one, with a note.
set -euo pipefail

usage() {
    sed -n '3,9s/^# \{0,1\}//p' "${0}" >&2
    exit 2
}

[[ "${1:-}" == -h || "${1:-}" == --help ]] && usage

# The check could not run: refuse, or pass with a warning when the maintainer set the override on purpose.
cannot_check() {
    echo "release-ci: cannot read the CI runs of main: ${1}" >&2
    if [[ "${ANCHOR_RELEASE_SKIP_CI_CHECK:-}" == 1 ]]; then
        echo "release-ci: WARNING: ANCHOR_RELEASE_SKIP_CI_CHECK=1, the CI state of main was NOT checked" >&2
        exit 0
    fi
    echo "release-ci: refusing; fix the cause, or set ANCHOR_RELEASE_SKIP_CI_CHECK=1 to release without this check" >&2
    exit 1
}

command -v gh >/dev/null 2>&1 || cannot_check "gh is not installed"
command -v jq >/dev/null 2>&1 || cannot_check "jq is not installed"

runs=$(gh run list --branch main --limit 100 --json workflowName,conclusion,event,createdAt,status 2>&1) ||
    cannot_check "gh run list failed: ${runs}"

# Per workflow the newest finished run (createdAt sorts as text); a newer unfinished run is only noted.
report=$(printf '%s' "${runs}" | jq -r '
  map(select(.event != "pull_request"))
  | group_by(.workflowName)
  | .[]
  | sort_by(.createdAt) | reverse
  | (map(select((.conclusion // "") != "")) | first) as $done
  | (if (.[0].conclusion // "") == "" then "note\t\(.[0].workflowName)\t\(.[0].event)\t\(.[0].createdAt)\tstill running" else empty end),
    (if $done == null then "none\t\(.[0].workflowName)\t-\t-\tno finished run"
     elif ($done.conclusion | IN("success", "skipped", "neutral")) then "ok\t\($done.workflowName)\t\($done.event)\t\($done.createdAt)\t\($done.conclusion)"
     else "red\t\($done.workflowName)\t\($done.event)\t\($done.createdAt)\t\($done.conclusion)" end)
') || cannot_check "gh run list returned unreadable JSON"

red=0
seen=0
while IFS=$'\t' read -r kind workflow event created conclusion; do
    [[ -n "${kind}" ]] || continue
    case "${kind}" in
    ok)
        seen=$((seen + 1))
        echo "release-ci: ${workflow} (${event}, ${created}): ${conclusion}"
        ;;
    note) echo "release-ci: note: newest ${workflow} run (${event}, ${created}) is ${conclusion}; judging the older finished one" ;;
    none) echo "release-ci: note: ${workflow} has ${conclusion} on main" ;;
    red)
        seen=$((seen + 1))
        red=1
        echo "release-ci: RED: ${workflow} (${event}, ${created}) ended ${conclusion}" >&2
        ;;
    *) ;;
    esac
done <<<"${report}"

if ((red == 1)); then
    echo "release-ci: a red run on main blocks a release tag; fix main, let the workflow pass, then release" >&2
    exit 1
fi
if ((seen == 0)); then
    cannot_check "no finished workflow run on main"
fi
echo "release-ci: main is green"
