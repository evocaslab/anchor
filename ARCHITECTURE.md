# Architecture

Reviewed against the code on 2027-01-01.

`anchor` is a Rust library, not a service: the Postgres and sqlx basics every evocaslab service needs (the pool, the
database URL, the error type, applying migrations and checking the schema version, throwaway test databases, and an
optional job queue). It applies no schema and has no runnable unit; a consumer service links it and owns its
migrations. It is delivered as a git tag and, once the release workflow's publish job is switched on, as
`evocaslab-anchor` on crates.io. Rules:
The org's `architecture-diagrams` practice.

Colours repeat what the shapes already say (person: stadium, service: box, store: cylinder, external: dashed outline),
see the palette in that practice.

## Context

```mermaid
flowchart LR
    accTitle: Context of anchor
    accDescr: A consumer service links the anchor library. The service owns its migrations directory and talks to an external Postgres server through anchor's pool.
    svc["Consumer service [Rust]"] -->|"links, calls [crate]"| lib["anchor [library]"]
    svc -->|"embeds [sqlx::migrate!]"| mig[("Consumer migrations directory")]
    lib -->|"connects, migrates [sqlx]"| pg["Postgres [external]"]
    classDef service fill:#D9EAF3,stroke:#0072B2,stroke-width:2px,color:#1B1F24
    classDef store fill:#E0ECE0,stroke:#2E7D32,stroke-width:2px,color:#1B1F24
    classDef external fill:#E9E9E9,stroke:#6E6E6E,stroke-width:2px,color:#1B1F24,stroke-dasharray:5 3
    class svc,lib service
    class mig store
    class pg external
```

## Containers

anchor has no runnable unit. The view draws the consumer's process with anchor's parts inside it, the Postgres server,
and what the `testing` feature adds in tests: a throwaway database cloned from a template.

```mermaid
flowchart TB
    accTitle: Containers of anchor
    accDescr: In the consumer process the pool, migrations and error parts of anchor talk to the Postgres server. With the jobs feature the worker loop runs the consumer's handlers and the jobs part reads and writes the job tables. In tests the testing part creates a throwaway database from a migrated template on the same server.
    subgraph proc["Consumer process"]
        worker["worker loop [anchor::worker, feature jobs]"] -->|"claims, settles [calls]"| jobs["job queue [anchor::jobs, feature jobs]"]
        jobs -->|"reads, writes job tables [sqlx]"| pg
        pool["pool [anchor::pool]"] -->|"opens connections [sqlx]"| pg[("Postgres server")]
        mig["migrations [anchor::migrations]"] -->|"uses [PgPool]"| pool
        err["error [anchor::error]"] -->|"wraps failures of [DbError]"| pool
        tdb["TestDb [anchor::testing, feature testing]"] -->|"connects through [connect]"| pool
    end
    tdb -->|"CREATE DATABASE, DROP DATABASE [admin URL]"| pg
    pg -->|"holds [per test]"| scratch[("Throwaway database")]
    classDef service fill:#D9EAF3,stroke:#0072B2,stroke-width:2px,color:#1B1F24
    classDef store fill:#E0ECE0,stroke:#2E7D32,stroke-width:2px,color:#1B1F24
    class pool,mig,err,tdb,jobs,worker service
    class pg,scratch store
```

Postgres is drawn as a store here because the library's whole job is to reach it; it stays an external system in the
context view.

## Codemap

`src/lib.rs` declares the modules (`src/lib.rs:20-28`) and re-exports the common names; the module table is in its
crate doc (`src/lib.rs:3-10`).

- `src/pool.rs`: `PoolConfig` (every knob explicit), `connect`, `connect_lazy`, `connect_options`, `normalize_url`.
  Owns the URL forms (a `+driver` suffix is dropped, a non-PostgreSQL scheme fails) and forces `TimeZone=UTC`. Must not
  know about migrations or tests.
- `src/error.rs`: `DbError` (`Sqlx`, `Migrate`, `Config`), `is_unique_violation`, `begin`. Must not know a consumer's
  error type; the consumer maps `DbError` and `SchemaError` itself.
- `src/migrations.rs`: `migrate` (the release step), `head_version`, `check_schema` (version based, `SchemaError`),
  `compare_versions`, `schema_check` / `evaluate_prefixed_versions` (prefixed history for readiness, `SchemaStatus`),
  `schema_dump`, `missing_columns` (contract-step check), `is_up`. Takes the consumer's `&'static Migrator`; embeds no
  migration of its own. The migrator's table name joins the SQL only after `checked_table_name` accepts it as a plain
  identifier.
- `src/testing.rs` (feature `testing`, dev use only): `TestDb` (`from_template`, `migrated`, `empty`, `cleanup`, drop
  on a helper thread), `admin_url_from_env`, `with_database`, `quote_ident`, `retry`, `upgrade_and_dump`,
  `assert_upgrade_matches_snapshot!`, and the query assertions `count_queries` / `assert_same_query_count`,
  `unindexed_foreign_keys` / `assert_foreign_keys_indexed`, `session_time_limits` / `assert_time_limits`, and
  `parse_explain_plan` / `assert_uses_index`. Depends on `pool` and `migrations`, never the reverse.
- Feature `testing` (`Cargo.toml`): adds the `testing` module, pulls only `tracing` (already a transitive dependency of
  `sqlx-core`), and adds nothing to a production build; the crate's own tests enable it through a dev-dependency on
  itself.
- `src/jobs.rs` (feature `jobs`): the queue as plain functions (`enqueue`, `enqueue_in`, `enqueue_unique`,
  `enqueue_unique_in`, `claim`, `extend`,
  `complete`, `fail`, `release`, heartbeats, `prune`, `list_dead`, `retry`), `Job`, `JobError`, `Backoff`. Knows no
  handler; the database's `now()` is the only clock.
- `src/worker.rs` (feature `jobs`): `run_worker`, `WorkerConfig`, `trait Handler`. Runs no query of its own; it calls
  `jobs`.
- `sql/jobs.sql`: the template of the queue's two tables (`anchor_jobs`, `anchor_worker_heartbeats`), exposed as
  `jobs::SCHEMA_SQL`. The consumer copies it into its migrations and grants access there
  ([D-261206](docs/decisions/D-261206-job-queue-tables.md)).
- Tests: `tests/practices.rs` (pure logic, the practices the library promises), `tests/database.rs` and
  `tests/jobs.rs` (need a server), `tests/migrations/`, `tests/migrations_prefixed/` (fixture migrations for those tests only).
- Domain and schema view: no ERD; the two job tables are unrelated to each other and are described in `sql/jobs.sql`.

## Flows

Start-up of a consumer: the release step migrates, the server checks the version and refuses a database that is not at
its head; `is_up` is the bounded readiness probe.

```mermaid
sequenceDiagram
    accTitle: Start-up flow
    accDescr: The release step connects and migrates. The server connects, checks the schema version and refuses to start when the database is behind. The readiness probe calls is_up.
    participant R as Release step
    participant S as Server
    participant A as anchor [crate]
    participant P as Postgres [external]
    R->>A: connect, migrate
    A->>P: apply pending migrations under an advisory lock
    S->>A: connect, check_schema
    A->>P: read the migrations table
    P->>A: applied versions
    A->>S: Ok, or SchemaError and the server stops
    S->>A: is_up with a time limit
    A->>P: SELECT 1
```

A test run with `TestDb`: clone, use, drop.

```mermaid
sequenceDiagram
    accTitle: Test database flow
    accDescr: A test creates a database from a migrated template through the admin connection, uses its pool, then cleanup drops it. Drop does the same best effort when the test panics.
    participant T as Test
    participant D as TestDb [anchor::testing]
    participant P as Postgres [external]
    T->>D: from_template, admin URL, template name
    D->>P: CREATE DATABASE unique name TEMPLATE template
    D->>T: pool and URL of the new database
    T->>P: queries through the pool
    T->>D: cleanup
    D->>P: close the pool, DROP DATABASE WITH FORCE
```

## State machines

A job (column `state` of `anchor_jobs`, feature `jobs`). A claim counts an attempt; a release takes it back. A dedupe
key is held while the job is `queued` or `running`; `retry` is refused while another such job holds it.

```mermaid
stateDiagram-v2
    accTitle: Lifecycle of a job
    accDescr: An enqueued job is queued. A claim makes it running. A running job becomes done on success, queued again after a transient failure with attempts left, after a release or after an expired lease is claimed, and dead after a permanent failure or the last attempt. Retry puts a dead job back to queued. Prune deletes old done jobs.
    [*] --> queued: enqueue
    queued --> running: claim
    running --> running: lease expired, claim by another worker
    running --> done: complete
    running --> queued: fail (transient, attempts left)
    running --> queued: release
    running --> dead: fail (permanent or last attempt)
    running --> dead: lease expired on the last attempt
    dead --> queued: retry
    done --> [*]: prune
```

Nothing else models a lifecycle; `TestDb` carries only a `dropped` flag.

## Invariants

Each is enforced by a test where a tool can.

- anchor applies no schema and ships no migrations: no `migrations/` directory at the crate root and no DDL in `src/`
  (`tests/practices.rs`, `anchor_owns_no_schema`). Its one SQL file is the job queue's template, with every table
  prefixed `anchor_` (`the_job_tables_are_a_prefixed_template_for_the_consumer`).
- `jobs` and `worker` are feature-gated (`jobs_and_its_worker_are_a_feature`).
- Every connection is forced to `TimeZone=UTC` (`tests/practices.rs`, `connections_are_forced_to_utc`).
- A URL that is not PostgreSQL fails loudly (`a_url_that_is_not_postgres_fails_loudly`).
- Every pool setting is explicit and the pinned defaults are tested (`a_pool_config_states_every_value`).
- `testing` is feature-gated: `src/lib.rs:25-26` puts `pub mod testing` behind `cfg(feature = "testing")`, so a
  production build carries none of it (`tests/architecture.rs`, `testing_is_a_feature_and_off_by_default`).
- Only `src/pool.rs` builds connection options, and it sets `TimeZone=UTC` there, so every URL form and every
  `TestDb` connection gets it (`only_pool_builds_connection_options_and_forces_utc`).
- Only `src/migrations.rs`, `src/jobs.rs` and `src/testing.rs` (feature `testing`: introspection, plus `ANALYZE` and
  `EXPLAIN` in `assert_uses_index`) run queries (`only_migrations_jobs_and_testing_run_queries`); modules depend
  downwards only: `error`, then `pool`, then `migrations`, then `testing`; `jobs`
  uses `error`, and `worker` sits above `jobs` (`modules_depend_only_downwards`).
- The page's pinned names are real: every `anchor::` tag in a diagram names a file in `src/`, every module is in the
  codemap, and a `[crate]` participant is the package `anchor`
  (`the_page_names_only_real_modules_and_all_of_them`, `the_crate_participants_name_the_package`).
- Only the release step calls `migrate`; the server only calls `check_schema` (rule in `src/migrations.rs` docs, not
  checkable by a tool).
