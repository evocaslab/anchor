---
id: D-261206-job-queue-tables
status: accepted
date: 2026-12-06
reopen_when: a service needs two independent queues in one schema, or anchor starts to own migrations
---

# The job queue's tables are a prefixed template the consumer copies

## Context

The queue (feature `jobs`) needs two tables. anchor so far owns no schema: the consumer embeds its migrations and
applies them in its release step. The queue is a generic port of one service's own code
([HQ jobs-and-integrations](https://github.com/evocaslab/hq/blob/main/practices/jobs-and-integrations.md)).

## Drivers

- One migrator per service: anchor must not add a second history to a database.
- No clash with a consumer's own table names.
- Static SQL: no table name assembled into a query.
- Few dependencies: a library's dependencies become every consumer's.

## Considered options

| Option | Fits the drivers | Cost |
| --- | --- | --- |
| **Fixed `anchor_` tables in `sql/jobs.sql`, copied into the consumer's migrations** (chosen) | yes | a later change of the tables is a new migration in each consumer |
| Table names set by the caller | no: every query assembled at run time | `AssertSqlSafe` and name checking everywhere |
| anchor embeds a migrator for its tables | no: a second migrations table and release step | version clashes with the consumer's `check_schema` |

## Decision

- Fixed names `anchor_jobs` and `anchor_worker_heartbeats`; one queue per schema. A service that shares a database
  with another keeps them apart with schemas and `search_path`.
- The id is a `bigint` identity, not a UUID: no extra dependency.
- The database's `now()` is the only clock, so workers on several hosts agree on leases. Only the jitter draw is
  injected (`Backoff::draw`).
- A worker claims only the kinds it has handlers for, so a newer producer can enqueue a kind an older worker ignores.

## Consequences

- Good: one release step, static SQL, `check_schema` covers the queue's tables like any other.
- Bad: a release that changes `sql/jobs.sql` needs a **Migration** line in the CHANGELOG with the statements to add.

## Confirmation

`tests/practices.rs`, `the_job_tables_are_a_prefixed_template_for_the_consumer` and `anchor_owns_no_schema`;
`tests/jobs.rs` applies the template to a throwaway database.
