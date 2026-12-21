# SPAWNER-CLI-ONLY-MCP-SERVER-DISABLED

- plan_source. sb1 item contract from the attended batch order, owner order of 2026-12-14 and unmerged CLI migration commit 755bf7030. SHA-256 22c88043a48fa518b2446058bf5ebec2b5e0d698733eb6962aee4f1196938662
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. c651760b093a3aba50d54fe49643b794525143184e80b4e247ed6dce9a7cea99
- tree SHA-256. 59b576b6672a957188ec80609f69d65fdb5b8d54402e1b0e23b6401110029875
- evidence_after_deploy. Confirm the project config has no spawner entry and the installed CLI responds for spawn, status, result and wait; no deploy step is needed.

## Objective

Use the installed CLI for launches and remove the project-local spawner MCP registration.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-CLI-ONLY-MCP-SERVER-DISABLED — Use the installed CLI for launches and remove the project-local spawner MCP registration. owner order of 2026-12-14 and unmerged CLI migration commit 755bf7030

- D1. `.mcp.json:12` registers the spawner server. Remove that entry while retaining the distinct Omnigraph configuration. An already-running agent reloads its config normally.
- D2. `rust/pg-spawnd/src/run_query_cli.rs::installed` owns the CLI query and spawn surface; document spawn/status/result/wait using `tools/plangraph-spawn`. Use the routed `plangraph review` interface for attended reviews if confirmed, as shown by `rust/plangraph-cli/src/review.rs`.
- D3. Update references to the spawner MCP throughout the skill set, including generic server references in `skills/route-question/SKILL.md` and `skills/router-launch/SKILL.md`. Explicit hits include `skills/attended-implementer/references/placement.md`, `skills/router-heartbeat/SKILL.md` and `skills/routing-registry/SKILL.md`.

## State and ownership

The repository's project configuration owns server registration. No migration of records, active runs or daemon state is needed. Operators use the installed CLI against the same owner records.

## Call paths

- E1. `skills/plangraph-spawn/SKILL.md` and `skills/attended-implementer/SKILL.md` are the writer/operator entry docs.
- E2. `.mcp.json` and the skill tree are checked together by a recursive Rust regression with a planted stale reference.

## Reuse

- R1. Use `tools/plangraph-spawn`, `rust/pg-spawnd/src/run_query_cli.rs::execute` and the existing repository-relative Rust fixture approach in `rust/plangraph-cli/src/brief_tests.rs`.

## Tests

- X1. E1, changed. cargo target plangraph_cli::spawner_cli_skill_tests::spawner_cli_only_documents_installed_commands. Asserts B1's command guidance.
- X2. E2, changed. cargo target plangraph_cli::spawner_cli_skill_tests::spawner_cli_only_refuses_mcp_references. Asserts B2's configuration and scan checks.

## Non-goals

- N1. Keep daemon transport, records, deployment and other MCP servers outside this change.

## Open questions

- Should attended reviews use `plangraph review` explicitly or the generic `plangraph-spawn` form? Options are the scoped review CLI from follow-up 781370df4 or one general CLI form. Default is the existing scoped review CLI for attended reviews.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Skills give CLI commands for the documented operations. | X1 |
| B2 | E2 | No legacy spawner tool name remains in skills/config; a planted stale reference fails and Omnigraph remains registered. | X2 |
