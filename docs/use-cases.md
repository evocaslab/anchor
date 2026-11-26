# Use cases

Who uses anchor and for what. Each case names the call that serves it; the details are in the
[README](../README.md#use) and the crate docs. anchor is a library: the actor is always a Rust service (or its tests)
that links it.

| As a ... | I want to ... | So that ... | anchor gives |
| --- | --- | --- | --- |
| service | open a pool from the URL in my config, in any of the usual spellings | one config value works for the Rust and the Python tools | `connect`, `connect_lazy`, `normalize_url` (`postgres://`, `postgresql://`, `postgresql+driver://`) |
| service | set every pool limit on purpose | the pool never runs on a default nobody chose | `PoolConfig::new(max, acquire_timeout)` and its public fields |
| service | cap a runaway statement and a transaction left open | one slow query or a stuck worker cannot hold locks for ever | `PoolConfig::with_session_timeouts(statement, idle_in_transaction)` |
| service | get timestamps in UTC whatever the server's setting | times compare and store alike everywhere | every connection sets `TimeZone=UTC` |
| release step | apply the pending migrations once, safely when two run at once | a deploy migrates before the new binary serves | `migrate` (sqlx's advisory lock) |
| service at start | refuse a database that is behind my migrations, but accept one that is ahead | a rolling deploy works and a forgotten migration stops the start | `check_schema` -> `SchemaError::{Missing, Dirty, Behind, Gap}` |
| service | answer a readiness probe within a limit | a hung database makes the probe fail, not hang | `is_up(pool, timeout)` |
| service | tell a duplicate row from other database errors | I can answer "already exists" instead of a server error | `DbError::is_unique_violation(constraint)` |
| test suite | get a fresh, migrated database per test and drop it afterwards | tests run in parallel without sharing state | `TestDb::migrated`, `TestDb::from_template` (feature `testing`) |
| test suite | name my own environment variable for the admin URL | no service name is baked into the library | `admin_url_from_env(var)` |

## Not covered

- No schema, queries or repositories: the consumer owns its tables and SQL.
- No other databases than PostgreSQL, and no other migration tool than sqlx (an Alembic check stays in the caller).
- No mapping to HTTP or CLI errors: the caller maps `DbError` and `SchemaError` to its own error type.
