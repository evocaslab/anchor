# Brand book: anchor

anchor is a shared Rust library of EvoCASLab. It has no logo of its own: it carries the lab's umbrella brand
([evocaslab/site `docs/brand.md`](https://github.com/evocaslab/site/blob/main/docs/brand.md)) and is written as the
plain word **anchor**. Colours and the name live in [`brand/brand.yaml`](../brand/brand.yaml); no other file defines
them.

## Name

**anchor**, always lower-case, in text and in code (`anchor = { git = ... }`, `use anchor::...`). An anchor holds a
ship in place; the library holds a service to its database: the pool, the migrations and the readiness probe.

## Audience

Developers of Rust services on PostgreSQL and sqlx who want the database basics done once and tested, not copied per
service.

## Mission

Give every Rust service on PostgreSQL the same tested database basics (pool, URL handling, migrations, schema check,
readiness probe, test databases), so no service copies them again.

## Vision

A new service connects, migrates and tests against PostgreSQL by choosing anchor, and spends its code on its own schema.

## Values

1. **Small.** No schema, queries or error mapping of the consumer.
2. **Tested as a rule.** Each practice it claims is asserted by a test.
3. **Leaks nothing.** A database URL's password never reaches a log or an error message.
4. **Honest versions.** SemVer, a changelog entry per change, a migration line per breaking one.

## Tagline

PostgreSQL basics, set once.

## Voice

Plain and exact, short sentences, no hype. Name the module, the feature and the behaviour.

| Do | Do not |
| --- | --- |
| "the probe answers not ready while migrations are pending" | "rock-solid enterprise database layer" |
| Write the name lower-case: anchor | Write Anchor, ANCHOR or a stylised wordmark |

## Logo rules

- anchor has no mark. Where a picture is needed (a docs site header, a social card), use the EvoCASLab mark from
  evocaslab/site `public/brand/` unchanged, with the word "anchor" next to it in the body font.
- Do not draw an anchor-specific logo in this repo: a new mark is made in the HQ brand kit first and copied here.
