---
id: D-261130-prefixed-package-name
status: accepted
date: 2026-11-30
reopen_when: anchor is published to crates.io, or the umbrella name changes
---

# The package is `evocaslab-anchor`, the import stays `anchor`

## Context

anchor goes public (maintainer request R-2611301926-e098, HQ `just repos-public-ready` line `names`). Its package
was named `anchor`, a generic name: crates.io has no namespaces, and a public repo invites a later publish under a
name somebody else may already hold. HQ practice `naming-and-rebrand.md` (rules 2-4) gives every public library of
the lab the `evocaslab-` prefix on the package and keeps the short import name.

## Drivers

- A name the lab can own on any registry, the same scheme as the other public crates (`evocaslab-auth`,
  `evocaslab-keel`, `evocaslab-folio-*`).
- Consumers keep `use anchor::...`; a rename must not touch their code.

## Considered options

| Option | Fits the drivers | Cost | Hard to undo | Evidence |
| --- | --- | --- | --- | --- |
| **`evocaslab-anchor` with `[lib] name = "anchor"`** (chosen) | yes | one `package =` key per consumer | yes, once tagged | HQ `naming-and-rebrand.md` rules 2-4 |
| Keep `anchor` | no: a generic name, taken or contested on crates.io | none | no | - |
| Rename the import too (`evocaslab_anchor`) | no: every consumer's code changes | every `use` line | yes | - |

## Decision

In the context of making anchor public, facing a generic package name with no registry protection, we chose the
package name `evocaslab-anchor` with `[lib] name = "anchor"` over keeping `anchor` or renaming the import, to match
the lab's naming rule and keep consumer code unchanged, accepting a `package = "evocaslab-anchor"` key in every
consumer's `Cargo.toml` from the first tag after `v0.2.0`.

## Consequences

- Good: the registry name is the lab's; `use anchor::...` keeps working; `cargo update -p evocaslab-anchor` is the
  one new command for consumers.
- Bad: tags up to `v0.2.0` carry the old package name, so a consumer moving across that tag adds the `package` key
  in the same change (CHANGELOG **Migration** line).

## Confirmation

`Cargo.toml` `name = "evocaslab-anchor"` and `[lib] name = "anchor"`; the self dev-dependency uses the alias key;
HQ `just repos-public-ready evocaslab/anchor` line `names` is `ok`.
