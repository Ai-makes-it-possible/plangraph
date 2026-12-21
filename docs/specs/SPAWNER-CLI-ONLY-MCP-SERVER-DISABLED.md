# SPAWNER-CLI-ONLY-MCP-SERVER-DISABLED

- plan_source. sb1 item contract from the attended batch order, owner order of 2026-12-14 and unmerged CLI migration commit 755bf7030. SHA-256 22c88043a48fa518b2446058bf5ebec2b5e0d698733eb6962aee4f1196938662
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 526cb38a4e4acca26e64b66babfaf2b5db1fce1ccd0a0d8298bddf190c045e5f
- tree SHA-256. b3efa3ab5a481eb8dd513fb5931d57611473af70f95071b6f9218878b037fc6a
- evidence_after_deploy. No deployment for this readiness card. Attach the installed CLI command smoke receipt and the Rust paired-registration check results for the current checkout and cutover fixtures.

## Objective

Prepare the installed CLI guidance and a regression check for the project MCP cutover.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-CLI-ONLY-MCP-SERVER-DISABLED — Use the installed CLI for launches and remove the project-local spawner MCP registration. owner order of 2026-12-14 and unmerged CLI migration commit 755bf7030

- D1. The owner order calls for removing the spawner definition from `.mcp.json:12` and its enabled name from `.claude/settings.json:2` together. This card prepares the installed CLI and a Rust cutover check against fixtures. The proposed follow-up `plangraph:SPAWNER-MCP-REGISTRATION-RETIREMENT` owns both removals and the final closure evidence once registered and authorized.
- D2. Document the installed Rust `plangraph-spawn` binary, which delegates through `rust/pg-spawnd/src/bin/plangraph-spawn.rs` to `run_query_cli.rs::installed`. The checkout executable `tools/plangraph-spawn` invokes the Python CLI and is outside the documented production start path. For attended reviews use the scoped review command in `rust/plangraph-cli/src/review.rs`.
- D3. Update the mapped skills and public docs to describe the installed CLI while registration is still present. In the follow-up, remove the remaining legacy tool references once the project actually runs CLI-only. Preserve Omnigraph in both stages.

- D4. `tests/test_mcp_json_spawner.py:11–23` and `:37–78` require the existing server. Keep the entire Python file read-only. The D-7358 ten-line allowance cannot retire those tests in this card. The follow-up needs separate owner authorization covering the exact obsolete tests and config changes, preserving generic safeguards and recording Test-Removal lineage.

## State and ownership

The repository's project configuration owns server registration. Before documenting CLI-only adoption, verify the native production start path required by SPAWNER-ORCHESTRATOR-PARITY. No migration of records, active runs or daemon state is needed. Operators use the installed CLI against the same owner records.

## Call paths

- E1. `skills/plangraph-spawn/SKILL.md` and `skills/attended-implementer/SKILL.md` are the writer/operator entry docs.
- E2. The Rust config scanner tests paired fixtures: both existing entries, both removed, and each one-sided removal. Reject either one-sided fixture and prove strict CLI-only checks reject a planted stale reference in the cutover fixture. Check the real checkout for paired definitions using `rust/pg-policy/tests/repository_configuration.rs`.

## Reuse

- R1. Use the repo-relative fixture pattern in `rust/pg-policy/tests/repository_configuration.rs` and the installed binary's dispatch in `rust/pg-spawnd/src/run_query_cli.rs::execute`.

## Documentation

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/plangraph-cli/src/spawner_cli_skill_tests.rs` to `docs/SPAWNER.md`.

Register the installed spawn command in `capabilities.toml` and link its CLI-only usage in `docs/SPAWNER.md`.

## Tests

- X1. E1, changed. cargo target plangraph_cli::spawner_cli_skill_tests::spawner_cli_only_documents_installed_commands. Asserts B1's command guidance. Test files: `rust/plangraph-cli/src/spawner_cli_skill_tests.rs` (new).
- X2. E2, changed. cargo target plangraph_cli::spawner_cli_skill_tests::spawner_cli_only_checks_cutover_fixtures. Asserts B2's paired transition, stale reference and Omnigraph checks. Test files: `rust/plangraph-cli/src/spawner_cli_skill_tests.rs` (new).

## Non-goals

- N1. Keep the live MCP registration, enabled list, frozen tests, daemon transport and deployment outside this implementation card.

## Open questions

- Should attended reviews use `plangraph review` explicitly or the generic `plangraph-spawn` form? Options are the scoped review CLI from follow-up 781370df4 or one general CLI form. Default is the existing scoped review CLI for attended reviews.

- Register the proposed follow-up `plangraph:SPAWNER-MCP-REGISTRATION-RETIREMENT` before scheduling retirement. Parent closure awaits its authorized config and test retirement.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Skills give CLI commands for the documented operations. | X1 |
| B2 | E2 | The current paired registration and a fixture with both entries removed pass the transition check. Either one-sided removal fails. A planted legacy reference fails the strict fixture check and Omnigraph remains registered. | X2 |
| I3 | E2 | The proposed follow-up `plangraph:SPAWNER-MCP-REGISTRATION-RETIREMENT` removes the two configuration entries and remaining legacy skill references with authorized test retirement. This closes the parent item. | judged: separate authorized landing / both entries and stale references absent and tests green / linked item, follow-up diff, owner decision and test receipts |
