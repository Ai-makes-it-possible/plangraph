# SPAWNER-CLI-ONLY-MCP-SERVER-DISABLED

- plan_source. sb1 item contract from the attended batch order, owner order of 2026-12-14 and unmerged CLI migration commit 755bf7030. SHA-256 22c88043a48fa518b2446058bf5ebec2b5e0d698733eb6962aee4f1196938662
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 296b791926f6721ba9b656b60f5e0a61fef743b1929d620b89fd1a02e7b892c4
- tree SHA-256. 607b4fe9c5210f4cf64ec5e99072513e9a6c7af4b69988cc216f49413e3a575c
- evidence_after_deploy. Confirm the project config has no spawner entry and the installed CLI responds for spawn, status, result and wait; no deploy step is needed.

## Objective

Use the installed CLI for launches and remove the project-local spawner MCP registration.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-CLI-ONLY-MCP-SERVER-DISABLED — Use the installed CLI for launches and remove the project-local spawner MCP registration. owner order of 2026-12-14 and unmerged CLI migration commit 755bf7030

- D1. Remove the server definition from `.mcp.json:12` and its enabled name from `.claude/settings.json:2` together. Preserve Omnigraph and the enabled-server consistency checked by `rust/pg-policy/tests/repository_configuration.rs:12`.
- D2. Document the installed Rust `plangraph-spawn` binary, which delegates through `rust/pg-spawnd/src/bin/plangraph-spawn.rs` to `run_query_cli.rs::installed`. The checkout executable `tools/plangraph-spawn` invokes the Python CLI and is outside the documented production start path. For attended reviews use the scoped review command in `rust/plangraph-cli/src/review.rs`.
- D3. Update references to the spawner MCP throughout the skill set, including generic server references in `skills/route-question/SKILL.md` and `skills/router-launch/SKILL.md`. Explicit hits include `skills/attended-implementer/references/placement.md`, `skills/router-heartbeat/SKILL.md` and `skills/routing-registry/SKILL.md`.

- D4. Preserve the generic safeguards at `tests/test_mcp_json_spawner.py:26–34` and `:81–83`. The registration assertion at lines 11–23 and the wrapper-specific probe/tests at lines 37–78 require the old server. Land the replacement Rust configuration and CLI regression coverage first. Delete only those obsolete nodes and their now-unused imports, with Test-Removal trailers, in the same landing as both configuration removals. This exceeds D-7358's ten-line valve, so hold the removal and test deletion for the owner decision.

## State and ownership

The repository's project configuration owns server registration. Before documenting CLI-only adoption, verify the native production start path required by SPAWNER-ORCHESTRATOR-PARITY. No migration of records, active runs or daemon state is needed. Operators use the installed CLI against the same owner records.

## Call paths

- E1. `skills/plangraph-spawn/SKILL.md` and `skills/attended-implementer/SKILL.md` are the writer/operator entry docs.
- E2. Scan both configuration files and the skill tree with a Rust test that plants a stale reference. Run the existing repository configuration check for missing definitions. Stage the Python legacy registration and wrapper-probe retirement with the configuration removal, under the authorization in D4.

## Reuse

- R1. Use the repo-relative fixture pattern in `rust/pg-policy/tests/repository_configuration.rs` and the installed binary's dispatch in `rust/pg-spawnd/src/run_query_cli.rs::execute`.

## Documentation

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/plangraph-cli/src/spawner_cli_skill_tests.rs` to `docs/SPAWNER.md`.

Register the installed spawn command in `capabilities.toml` and link its CLI-only usage in `docs/SPAWNER.md`.

## Tests

- X1. E1, changed. cargo target plangraph_cli::spawner_cli_skill_tests::spawner_cli_only_documents_installed_commands. Asserts B1's command guidance.
- X2. E2, changed. cargo target plangraph_cli::spawner_cli_skill_tests::spawner_cli_only_refuses_mcp_references. Asserts B2's configuration and scan checks.

## Non-goals

- N1. Keep daemon transport, records, deployment and other MCP servers outside this change.

## Open questions

- Should attended reviews use `plangraph review` explicitly or the generic `plangraph-spawn` form? Options are the scoped review CLI from follow-up 781370df4 or one general CLI form. Default is the existing scoped review CLI for attended reviews.

- How may the obsolete Python registration tests be removed in the same landing as both config edits? Options are an explicit owner exception for the reviewed deletion or hold the removal after the Rust coverage lands. Default is hold pending authorization.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Skills give CLI commands for the documented operations. | X1 |
| B2 | E2 | No legacy spawner registration, enabled name or tool reference remains in the scans. A planted stale reference fails, Omnigraph remains registered, and retained generic config safeguards pass. | X2 |
