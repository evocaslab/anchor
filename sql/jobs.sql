-- The tables of anchor's job queue (feature `jobs`). Copy this file unchanged into the service's own migrations
-- directory (for example migrations/0005_anchor_jobs.sql): the service applies it with its own migrator. A later
-- change of these tables comes with a Migration line in anchor's CHANGELOG: the statements to add in a new migration.
--
-- The names are not schema-qualified: they land where the migrating role's search_path points, and the service that
-- uses them needs the same search_path. Two services that share one database keep their queues apart by schema.
--
-- A payload holds ids and small parameters only, never personal data, secrets or file content.
--
-- Grants are the service's own: a least-privilege application role needs SELECT, INSERT and UPDATE on anchor_jobs,
-- and SELECT, INSERT, UPDATE and DELETE on anchor_worker_heartbeats. DELETE on anchor_jobs is only for the role that
-- prunes.

CREATE TABLE anchor_jobs (
    id           bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind         text NOT NULL CHECK (length(kind) BETWEEN 1 AND 64),
    payload      jsonb NOT NULL DEFAULT '{}',
    state        text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued', 'running', 'done', 'dead')),
    attempts     integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    max_attempts integer NOT NULL DEFAULT 5 CHECK (max_attempts >= 1),
    run_after    timestamptz NOT NULL DEFAULT now(),
    leased_until timestamptz,
    leased_by    text,
    last_error   text CHECK (length(last_error) <= 2000),
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    finished_at  timestamptz,
    -- At most one queued or running job per kind and key (anchor_jobs_dedupe); NULL is never merged.
    dedupe_key   text CHECK (length(dedupe_key) BETWEEN 1 AND 200),
    CONSTRAINT anchor_jobs_running_has_lease
        CHECK (state <> 'running' OR (leased_until IS NOT NULL AND leased_by IS NOT NULL))
);

-- A claim scans queued rows by due time and running rows by lease expiry.
CREATE INDEX anchor_jobs_queued ON anchor_jobs (run_after) WHERE state = 'queued';
CREATE INDEX anchor_jobs_running ON anchor_jobs (leased_until) WHERE state = 'running';
-- A done or dead job gives its key up.
CREATE UNIQUE INDEX anchor_jobs_dedupe ON anchor_jobs (kind, dedupe_key) WHERE state IN ('queued', 'running');

CREATE TABLE anchor_worker_heartbeats (
    worker_id  text PRIMARY KEY,
    started_at timestamptz NOT NULL DEFAULT now(),
    beat_at    timestamptz NOT NULL DEFAULT now()
);
