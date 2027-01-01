# Why anchor

Services on PostgreSQL and [sqlx](https://github.com/launchbadge/sqlx) repeat the same code around the pool: timeouts,
a session time zone, a schema check at start that survives a rolling deploy, a readiness probe, throwaway test
databases and often a small job queue. anchor is that code, tested once, with your tables and queries left to you.

## When not to use it

- A pool and `sqlx::migrate!` are all you need. Use sqlx alone.
- You do not use sqlx with PostgreSQL.
- Jobs are the main thing you want: cron, workflows, a screen for failed jobs, or a wake-up the moment a job arrives.
  anchor's worker polls (every 2 s by default). Use a job library.

## Compared with

Checked on 2027-01-01.

| Alternative | Best at | Pick it instead when |
| --- | --- | --- |
| [sqlx](https://github.com/launchbadge/sqlx) | Checked SQL, pools, migrations and `#[sqlx::test]` databases | Those cover you; you write the rest yourself |
| [apalis-postgres](https://github.com/apalis-dev/apalis-postgres) | A job storage for apalis with `LISTEN`/`NOTIFY`, workflows and a web board | You want a job framework |
| [graphile_worker](https://github.com/leo91000/graphile_worker_rs) | Cron-like jobs, batches, `LISTEN`/`NOTIFY`, a CLI and an admin UI | You want a queue with operations tools |
| [underway](https://github.com/maxcountryman/underway) | Durable multi-step workflows and cron on PostgreSQL | The work is a chain of typed steps |
| [sqlxmq](https://github.com/Diggsey/sqlxmq) | A transactional queue on sqlx with `NOTIFY` polling and check-pointing | You want only a queue, with those |
| [pgtemp](https://github.com/boustrophedon/pgtemp) | Starts temporary PostgreSQL servers, as a library or a command | The tests have no PostgreSQL server to use |
| [hotpath](https://crates.io/crates/hotpath) | Runtime performance, memory and SQL profiling across sqlx, Diesel and SeaORM | You want live hot-path profiling rather than one-line test assertions |
| [explainsql](https://crates.io/crates/explainsql) | Interactive terminal diagnostic tool and index advisor for `EXPLAIN (ANALYZE, BUFFERS)` | You want an interactive TUI to investigate slow plans |
| [explained](https://crates.io/crates/explained) | Wrapping `EXPLAIN` through a PostgreSQL helper function | You only need an `EXPLAIN` wrapper and no N+1, FK or timeout checks |

anchor is for the parts around these: `check_schema` passes on a database that is ahead of the binary and names what
is missing otherwise (sqlx's `Migrator::run` applies migrations instead), test databases can be cloned from a
template, query assertions (`assert_same_query_count`, `assert_foreign_keys_indexed`, `assert_time_limits`,
`assert_uses_index`) reuse `sqlx` and `tracing` (already pulled by `sqlx-core`) with zero extra crates, and the queue
is optional and small, with tables you copy into your own migration.

## What stays out

Your tables, queries and migrations; cron and workflows; a web screen; running a PostgreSQL server.

## Sources

Searched crates.io and GitHub for: sqlx test databases; PostgreSQL job queues for Rust; sqlx query counter, N+1 test
helpers, PostgreSQL foreign-key index checks and `EXPLAIN` assertions. Read on 2026-12-31 and 2027-01-01: the READMEs
and crate listings of the repositories above, and the source of sqlx 0.9 (`Migrator`, `QueryLogger`, PostgreSQL testing
support). Other tools may exist.
