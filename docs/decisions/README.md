# Decisions

Decisions that are costly to reverse or easy to forget the reason for. One file per decision:
`D-YYMMDD-<slug>.md`, with YAML front matter (`id` equal to the file name, `status`: proposed, accepted, rejected,
deprecated or superseded with `superseded_by`, `date`, `reopen_when`) and the sections `Context`, `Drivers`,
`Considered options` (a table with at least two rows), `Decision`, `Consequences` and `Confirmation`. `dossier check`
(line `decisions`) checks the format.

A decision is never edited away: a later one supersedes it and says so.

| Record | Decision |
| --- | --- |
| [D-261130-prefixed-package-name](D-261130-prefixed-package-name.md) | the package is `evocaslab-anchor`, the import stays `anchor` |
