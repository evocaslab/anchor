# Brand book: anchor

anchor is a shared Rust library of EvoCASLab. Its logo is a generated letter mark in the family colours: it carries
the lab's umbrella brand and writes its name in lower case. Colours and the name live in
[`brand/brand.yaml`](../brand/brand.yaml); no other file defines them.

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

The logo is a generated letter mark: the letters AN on a circle in the family accent colour, and the letter A alone at
small sizes. Nobody drew it: [brandforge](https://github.com/evocaslab/brandforge) makes it, the wordmark, the icons
and the colour tokens in [`brand/generated/`](../brand/generated/) from the `mark:` line of
[`brand/brand.yaml`](../brand/brand.yaml). After a change there, run `brandforge build .` and commit what it wrote.
This needs a brandforge that knows `mark:` (0.4.0 or a build from its main branch).

- The family colours are shared with the sibling libraries; the letters and the shape are anchor's own.
- Do not draw another logo by hand in this repo. A drawn mark, if one is ever wanted, is added as a master in
  `brand.yaml` and replaces the generated one.
