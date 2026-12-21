# PLACEMENT-R10-CUTOVER

plan_source: Supplied item contract for plangraph:PLACEMENT-R10-CUTOVER, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 23bab1570dd00e0a07d15ed5ba8a82d1a775fee98cf8c445872bb9bbf0c3c2a0
tree SHA-256: bee32b6e25f34be511c2f3dfb05194394e8448c6099c104501e5d16268c99e19
evidence_after_deploy: Record drain by host, caller-check read-back, one admitted CLI and MCP run each with shared seat accounting, old/remote lookup across restart, and config read-back after each recycle. Under the cleanup GO, attach seven consecutive days without legacy use and confirm no Python MCP process remains.

## Objective

Resolve every session's spawner MCP entry to the daemon shim under the cutover policy.

## Decision sources

D-6524, D-6528 and D-6598 select the Rust engine, with live GO per SHA under D-825. Gate cutover on R6B admission, R8 policy, R8B rules, R9 session launch and prompt-guard completion. Before first switch, prove that no Python-origin live run remains anywhere and that old and remote IDs are readable after daemon restart. The committed `.mcp.json` currently starts the Python module. `rust/pg-spawnd/src/shim.rs` already transports stdio to the daemon.

Q1. Which fleet configuration files and managed service definitions are authoritative for the cutover? Choose between the attended data checkout's rollout manifest, or an approved host inventory of installed config paths. The proposed default is to use the rollout manifest and compare against installed read-back. The public checkout contains the project MCP config. Add the external paths from the approved inventory to the live-step card before dispatch.
Q2. What provisioned caller identity binds routing and watchdog authority? Choose between an existing verified service/session identity or an explicitly provisioned dedicated peer identity. The proposed default is to reuse the verified identity once the owner names it. A caller-provided role string is insufficient.

## State and ownership

Session policy owns the endpoint choice. Keep a per-launch derived MCP config staged with permissions equivalent to the source. Replace only the spawner entry and preserve other MCP configuration. Resolve the effective entry again on the host that executes the session, including stale saved or forwarded configs. Never overwrite the source config. Handle unavailable daemon or invalid identity as a named refusal under shim policy. Preserve the explicit rollback policy during the seven-day observation interval. Count compatibility use from trusted serving evidence and start that interval at the last use.

## Call paths

E1. Resolve in the session launch path before assembling the command and in target-side SSH launch. Respawn follows the same resolver even with retained paths. `rust/pg-spawnd/src/session/mod.rs::run`, `rust/pg-spawnd/src/session/remote.rs`.
E2. Serve session tools and catalog queries through `rust/pg-spawnd/src/tools.rs::dispatch`. Use the durable record and owner lookup for result/status and verify CLI and MCP share R6B's admitted launch path.
E3. Apply one rule 2.5 actor check to launch, stop and relaunch from all supported doors. Resolve peer identity at `rust/pg-spawnd/src/serve.rs` and enforce it on the lifecycle mutation path. A denied call leaves session and run records untouched.

E4. Port the project MCP contract checks in `tests/test_mcp_json_spawner.py` to the Rust target before deleting the displaced Python suite. Preserve the declared server roster, absence of embedded sensitive values, local gateway input precedence, line-ending handling, optional inputs, and the changelog and endpoint assertions. Daemon startup supplies the existing gateway inputs before accepting shim traffic.

## Reuse

Keep the shim, launcher record, remote staging and owner lookup. R11 owns the planner and adapter removal. The cleanup GO retires the policy fallback and the deployed Python MCP server processes after seven quiet days. Source-module deletion is a separate port because the MCP helpers still refer to the module and fixture suites still import it. See `src/plangraph/spawner/mcp_limits.py:134` and `tests/test_spawn_mcp.py:4`. The cutover keeps those import contracts, including `src/plangraph/spawner/mcp.py`.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/tests/fleet_launch_parity.rs`, `stale_local_and_remote_mcp_configs_resolve_to_selected_endpoint` drives fresh session and saved-config respawn.
- **E2**, new test in a changed file, `rust/pg-spawnd/tests/mcp_run_receipts.rs`, `daemon_cutover_reads_old_and_remote_runs_after_restart` drives real shim round-trip around daemon restart.
- **E3**, new test in a changed file, `rust/pg-spawnd/tests/session_lifecycle.rs`, `session_mutations_require_router_or_watchdog_identity` drives ordinary session and authorized caller controls.

- **E4**, new test in a changed file, `rust/pg-spawnd/tests/mcp_run_receipts.rs`, `project_mcp_config_uses_shim_and_preserves_gateway_precedence` drives the committed project MCP config and the daemon's gateway input resolution.

## Non-goals

Spawning and authorization remain inside the existing daemon lifecycle. A recycle rolls sessions forward at their normal boundary.

Document this cut in `docs/spawner/MCP-CUTOVER.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_launch_parity --test mcp_run_receipts --test session_lifecycle` and the card smoke checks. Verify every listed E-row runs at its named target. Register the named fixture in the fleet-launch target's custom list/dispatch protocol. The smoke check requires both its exact listed name and the success line from its exact filtered run. Attach green CI and the item's required independent review.
