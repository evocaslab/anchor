#!/usr/bin/env bash
# Run a command with a throwaway PostgreSQL for the database tests.
# Usage: scripts/quality/with-postgres.sh <command> [args...]
# Starts postgres in a container on a random loopback port, exports ANCHOR_TEST_DATABASE_URL for the command and
# removes the container afterwards (EXIT trap; TERM and INT run it too). Labelled for `just machine-test-containers`
# (HQ practices/testing.md#throwaway-service-containers). When the variable is already set (CI service container,
# a dev server), the command just runs. Without it and without docker: fail with the fix.
set -euo pipefail

if [[ -n "${ANCHOR_TEST_DATABASE_URL:-}" ]]; then
    exec "$@"
fi
if ! command -v docker >/dev/null 2>&1; then
    echo "with-postgres: no ANCHOR_TEST_DATABASE_URL and no docker; start Docker or set the URL" >&2
    exit 1
fi

image="${ANCHOR_TEST_PG_IMAGE:-postgres:18-alpine}"
name="anchor-test-pg-$$"
if [[ -r /proc/sys/kernel/random/boot_id ]]; then
    boot="$(tr -d '\n-' </proc/sys/kernel/random/boot_id)"
else
    boot="$(sysctl -n kern.boottime | sed -E 's/.*sec = ([0-9]+).*/\1/')"
fi
expires=$(($(date +%s) + 3600))
trap 'docker rm -f "${name}" >/dev/null 2>&1 || true' EXIT
trap 'exit 143' TERM INT
docker run -d --rm --name "${name}" --label hq.test=1 --label "hq.test.owner=${boot}/$$" \
    --label "hq.test.host=$(hostname)" --label "hq.test.expires=${expires}" \
    -e POSTGRES_PASSWORD=test -e POSTGRES_HOST_AUTH_METHOD=trust \
    --tmpfs /var/lib/postgresql --shm-size=64m --memory=1g -p 127.0.0.1::5432 "${image}" \
    -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c max_connections=200 >/dev/null

port="$(docker port "${name}" 5432/tcp | head -n 1 | sed 's/.*://')"
export ANCHOR_TEST_DATABASE_URL="postgres://postgres:test@127.0.0.1:${port}/postgres"
# The tests wait for the server themselves (40 x 500 ms).
"$@"
