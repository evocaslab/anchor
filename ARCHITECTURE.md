# Architecture

Reviewed against the code on 2026-11-26.

`anchor` is a Rust library, not a service: the Postgres and sqlx basics every evocaslab service needs (the pool, the
database URL, the error type, applying migrations and checking the schema version, throwaway test databases). It has no
schema, no queries of its own and no runnable unit; a consumer service links it and owns its migrations. Rules:
[HQ architecture-diagrams](https://github.com/evocaslab/hq/blob/main/practices/architecture-diagrams.md).

Colours repeat what the shapes already say (person: stadium, service: box, store: cylinder, external: dashed outline),
see the [palette](https://github.com/evocaslab/hq/blob/main/practices/architecture-diagrams.md#colour).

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
    accDescr: In the consumer process the pool, migrations and error parts of anchor talk to the Postgres server. In tests the testing part creates a throwaway database from a migrated template on the same server.
    subgraph proc["Consumer process"]
        pool["pool [anchor::pool]"] -->|"opens connections [sqlx]"| pg[("Postgres server")]
        mig["migrations [anchor::migrations]"] -->|"uses [PgPool]"| pool
        err["error [anchor::error]"] -->|"wraps failures of [DbError]"| pool
        tdb["TestDb [anchor::testing, feature testing]"] -->|"connects through [connect]"| pool
    end
    tdb -->|"CREATE DATABASE, DROP DATABASE [admin URL]"| pg
    pg -->|"holds [per test]"| scratch[("Throwaway database")]
    classDef service fill:#D9EAF3,stroke:#0072B2,stroke-width:2px,color:#1B1F24
    classDef store fill:#E0ECE0,stroke:#2E7D32,stroke-width:2px,color:#1B1F24
    class pool,mig,err,tdb service
    class pg,scratch store
```

Postgres is drawn as a store here because the library's whole job is to reach it; it stays an external system in the
context view.

## Codemap

`src/lib.rs` declares the modules (`src/lib.rs:17-21`) and re-exports the common names; the module table is in its
crate doc (`src/lib.rs:3-9`).

- `src/pool.rs`: `PoolConfig` (every knob explicit), `connect`, `connect_lazy`, `connect_options`, `normalize_url`.
  Owns the URL forms (a `+driver` suffix is dropped, a non-PostgreSQL scheme fails) and forces `TimeZone=UTC`. Must not
  know about migrations or tests.
- `src/error.rs`: `DbError` (`Sqlx`, `Migrate`, `Config`), `is_unique_violation`, `begin`. Must not know a consumer's
  error type; the consumer maps `DbError` and `SchemaError` itself.
- `src/migrations.rs`: `migrate` (the release step), `head_version`, `check_schema` (version based, `SchemaError`),
  `compare_versions`, `is_up`. Takes the consumer's `&'static Migrator`; embeds no migration of its own. The
  migrator's table name joins the SQL only after `checked_table_name` accepts it as a plain identifier.
- `src/testing.rs` (feature `testing`, dev use only): `TestDb` (`from_template`, `migrated`, `empty`, `cleanup`, drop
  on a helper thread), `admin_url_from_env`, `with_database`, `quote_ident`, `retry`. Depends on `pool` and
  `migrations`, never the reverse.
- Feature `testing` (`Cargo.toml`): adds the `testing` module and nothing to a production build; the crate's own tests
  enable it through a dev-dependency on itself.
- Tests: `tests/practices.rs` (pure logic, the practices the library promises), `tests/database.rs` (needs a server),
  `tests/migrations/` (fixture migrations for those tests only).
- Domain and schema view: none. anchor has no schema, so there is no ERD.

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

None. No type in the source models a lifecycle; `TestDb` carries only a `dropped` flag.

## Invariants

Each is enforced by a test where a tool can.

- anchor owns no schema and no migrations: no `migrations/` directory at the crate root and no DDL in `src/`
  (`tests/practices.rs`, `anchor_owns_no_schema`).
- Every connection is forced to `TimeZone=UTC` (`tests/practices.rs`, `connections_are_forced_to_utc`).
- A URL that is not PostgreSQL fails loudly (`a_url_that_is_not_postgres_fails_loudly`).
- Every pool setting is explicit and the pinned defaults are tested (`a_pool_config_states_every_value`).
- `testing` is feature-gated: `src/lib.rs:20-21` puts `pub mod testing` behind `cfg(feature = "testing")`, so a
  production build carries none of it (`tests/architecture.rs`, `testing_is_a_feature_and_off_by_default`).
- Only `src/pool.rs` builds connection options, and it sets `TimeZone=UTC` there, so every URL form and every
  `TestDb` connection gets it (`only_pool_builds_connection_options_and_forces_utc`).
- Only `src/migrations.rs` runs queries (`only_migrations_runs_queries`); modules depend downwards only: `error`, then
  `pool`, then `migrations`, then `testing` (`modules_depend_only_downwards`).
- The page's pinned names are real: every `anchor::` tag in a diagram names a file in `src/`, every module is in the
  codemap, and a `[crate]` participant is the package `anchor`
  (`the_page_names_only_real_modules_and_all_of_them`, `the_crate_participants_name_the_package`).
- Only the release step calls `migrate`; the server only calls `check_schema` (rule in `src/migrations.rs` docs, not
  checkable by a tool).
