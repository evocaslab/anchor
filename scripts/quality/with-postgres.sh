#!/usr/bin/env bash
# Run a command with a throwaway PostgreSQL for the database tests.
# Usage: scripts/quality/with-postgres.sh <command> [args...]
# Starts postgres in a container on a random loopback port, exports ANCHOR_TEST_DATABASE_URL for the command and
# removes the container afterwards (EXIT trap; TERM and INT run it too). Labelled for `just machine-test-containers`
# (HQ practices/testing.md#throwaway-service-containers). When the variable is already set (CI service container,
# a dev server), the command just runs. Without docker but with the Postgres server binaries (the self-hosted CI
# runner image: no Docker socket, HQ practices/github-actions-runners.md), it starts a throwaway cluster with
# initdb and pg_ctl in a temp directory instead. With neither: fail with the fix.
set -euo pipefail

if [[ -n "${ANCHOR_TEST_DATABASE_URL:-}" ]]; then
    exec "$@"
fi

# The directory of initdb and pg_ctl: on PATH, else Debian's versioned folder (the newest one).
pg_bindir() {
    if command -v pg_ctl >/dev/null 2>&1 && command -v initdb >/dev/null 2>&1; then
        dirname "$(command -v pg_ctl)"
        return 0
    fi
    local dir
    dir="$(find /usr/lib/postgresql -maxdepth 2 -type d -name bin 2>/dev/null | sort -V | tail -n 1)"
    [[ -n "${dir}" && -x "${dir}/pg_ctl" && -x "${dir}/initdb" ]] || return 1
    echo "${dir}"
}

if ! command -v docker >/dev/null 2>&1; then
    if ! bindir="$(pg_bindir)"; then
        echo "with-postgres: no ANCHOR_TEST_DATABASE_URL, no docker and no Postgres server binaries;" \
            "start Docker, install postgresql or set the URL" >&2
        exit 1
    fi
    data="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/anchor-test-pg.XXXXXX")"
    trap '"${bindir}/pg_ctl" -D "${data}/db" -m immediate stop >/dev/null 2>&1 || true; rm -rf "${data}"' EXIT
    trap 'exit 143' TERM INT
    "${bindir}/initdb" -D "${data}/db" -U postgres --auth=trust --no-sync >/dev/null
    # A random loopback port; retry when another cluster holds it.
    started=""
    for _ in 1 2 3 4 5; do
        port=$((20000 + RANDOM % 20000))
        if "${bindir}/pg_ctl" -D "${data}/db" -l "${data}/server.log" -w -t 30 \
            -o "-h 127.0.0.1 -p ${port} -k ${data} -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c max_connections=200" \
            start >/dev/null; then
            started=1
            break
        fi
    done
    if [[ -z "${started}" ]]; then
        echo "with-postgres: pg_ctl could not start a cluster; log: ${data}/server.log" >&2
        cat "${data}/server.log" >&2 || true
        exit 1
    fi
    export ANCHOR_TEST_DATABASE_URL="postgres://postgres@127.0.0.1:${port}/postgres"
    "$@"
    exit $?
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
