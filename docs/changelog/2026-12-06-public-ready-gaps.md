# chore/public-ready-gaps: clear the public-profile findings

- The test database's private helper `admin_connection` is now `maintenance_connection`: it connects to the maintenance
  database, and the old name read as an unguarded admin handler to the scanner.
- The `curl | sh` install hint in `needs.yaml` carries an `ommascan:ignore` with its reason (it is never run).
- The docs-site backlog item moved to HQ: a public repo keeps no backlog files.
- Tests: `just q-check`.
