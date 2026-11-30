---
id: B-261130-docs-site
status: blocked
blocked_by: evocaslab/anchor#16
requested: 2026-11-30
area: docs
---

# Docs site at docs.evocaslab.com/anchor

Going public (request R-2611301926-e098) added the Pages deploy workflow as a draft:
`.github/workflow-drafts/pages.yml` (the repo-template draft, adapted). It copies `docs/site/` into the site, and
that folder does not exist yet.

Done when: `docs/site/` holds an overview page (what anchor is, the install snippet, links to the README, CHANGELOG
and the API docs) with rel=canonical on `https://docs.evocaslab.com/anchor/` and the CSP `<meta>` tag, plus
`llms.txt`; the draft is moved to `.github/workflows/pages.yml` after the repo is public; the Pages source is set
(`gh api -X POST repos/evocaslab/anchor/pages -f build_type=workflow`) and the `github-pages` environment is limited
to `main`; HQ `just repos-public-ready evocaslab/anchor` line `docs-site` is `ok` on the public repo.

## Progress

- 2026-11-30: `docs/site/` written (overview page with rel=canonical and the meta CSP, `style.css`, `llms.txt`;
  API docs are `cargo doc --open -p evocaslab-anchor` in the consumer, since there is no docs.rs) and the README
  names it (R-2611302305-c13a). Enabling Pages was denied to the agent, so it is the manual action
  [#16](https://github.com/evocaslab/anchor/issues/16). Left after #16 closes: move the draft to
  `.github/workflows/pages.yml`, land, and check `repos-public-ready evocaslab/anchor` line `docs-site`.
