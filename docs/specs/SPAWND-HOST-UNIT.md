# SPAWND-HOST-UNIT

- plan_source. sb1 item contract from the attended batch order, D-6524, D-6528 and one-door plan v9 step 1. SHA-256 5452e68f4e0ad2dd931749faac0b3bfa72c3bb0065bb24423b10d78e779c7c20
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. b57c78c1faf3720ad59cfe3188d5c9e269fc10c034b7c9b4e742b9612a9d3aaf
- tree SHA-256. 15f6fc892b5b6e07f93c2c7cdc749c38a1e244a6254a97d82fceea7deec030ba
- evidence_after_deploy. Collect controller-to-SSH readiness on the three registered hosts, one restart reconciliation receipt, per-host unit versions from host sync and a watchdog missing-readiness alert.

## Objective

Install a managed pg-spawnd service on each registered host and verify launch readiness through its serving instance.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWND-HOST-UNIT — Install a managed pg-spawnd service on each registered host and verify launch readiness through its serving instance. D-6524, D-6528 and one-door plan v9 step 1

- D1. `deploy/manifest.toml:359` registers the binary without a tracked serve unit. Install `pg-spawnd-serve.service` under its established name. The adapter cgroup check, RSS restart and host profile already key on this name (`rust/pg-spawnd/src/adapter_scope.rs:19`, `serve_rss.rs:177`, `rust/plangraph-cli/src/host_sync_profile.rs:13`). Use the site's service environment mechanism and existing unit owner.
- D2. Add a bounded readiness probe through the live daemon socket. The installed `pg-spawnd ready` client uses a readiness request parameter on the existing health operation. Handle the parameter in Rust and leave the advertised tool metadata and ordinary health reply intact. Verify state access, adapter import, the registered Claude, Codex, AGY and OpenCode executables and usable gateway settings inside the daemon. Return only check names, status and running version.
- D3. Keep SSH reachability and daemon readiness independent. `rust/pg-spawnd/src/worker_liveness.rs::check` collects readiness, and a separate persisted transition in `rust/worker-core/src/worker_host_liveness.rs` deduplicates unavailable, stale and recovery announcements and drains them via its existing `host_link::enqueue_worker_alert`. Preserve SSH placement state and the existing SSH alert stream. Register `pg-spawnd ready` in `capabilities.toml` under its `docs/SPAWNER.md` section.

## State and ownership

The service owns its canonical host state and local transport endpoint. Readiness is side-effect-free and returns typed missing prerequisites. Startup reconciliation runs from persisted records before readiness; roll forward or restore through the existing host-sync release owner. A restart retains ownership and cannot duplicate any active child.

## Call paths

- E1. `rust/pg-spawnd/src/cli.rs` queries the live socket with the existing framed JSON transport used by `rust/pg-spawnd/src/serve_tests.rs`. The daemon routes the existing health operation's internal readiness parameter from `rust/pg-spawnd/src/tools.rs::dispatch` to the bounded probe. The Python tool parity fixture remains valid.
- E2. `rust/plangraph-cli/src/host_sync_release/rollout_health.rs` verifies the version and readiness from the process in `deploy/systemd/pg-spawnd-serve.service` after install. Preserve adapter scoping and RSS replacement on this unit name.
- E3. `rust/pg-spawnd/src/worker_liveness.rs` obtains the same readiness result and submits it to the worker-core store. Call the existing outbox producer from worker-core. Keep the public SSH Observation struct unchanged by adding a separate readiness observation method.

## Reuse

- R1. Use `rust/pg-spawnd/src/adapter.rs::command` for matching runtime resolution, `rust/pg-spawnd/src/reconcile_serve.rs::configured` for startup, `rust/plangraph-cli/src/host_sync_release/unit_plan.rs` for installation and `rust/worker-core/src/worker_host_liveness.rs::drain_alerts` for alert delivery.

## Documentation

Create the listed one-rule fragments using the exact source path as the pattern. Map `deploy/systemd/pg-spawnd-serve.service` to `docs/SPAWNER.md`. Map `rust/pg-spawnd/src/ready.rs` to `docs/SPAWNER.md`.

Before dispatch, replace each docs-map placeholder in the card and tree with the canonical fragment path derived from the mapped source pattern by SHA-256. Recompute both spec digests after expansion. The placeholder identifies one fragment.

## Tests

- X1. E1, changed. cargo target pg-spawnd::serve::tests::spawnd_ready_checks_actual_launch_environment. Asserts B1's required prerequisites. Test files: `rust/pg-spawnd/src/serve_tests.rs` (changed).
- X2. E2, changed. cargo target host_sync_rollout::spawnd_host_unit_rollout_checks_ready. Asserts B2's managed rollout and restart proof. Test files: `rust/plangraph-cli/tests/host_sync_rollout.rs` (changed).
- X3. E3, changed. cargo target pg-spawnd::worker_liveness::tests::spawnd_ready_alerts_on_missing_daemon. Asserts B3's watchdog transitions. Test files: `rust/pg-spawnd/src/worker_liveness.rs` (changed).

- X4. E3, changed. cargo target worker_host_liveness::spawnd_ready_outbox_deduplicates_and_recovers. Asserts B3's readiness/outbox transitions. Test files: `rust/worker-core/tests/worker_host_liveness.rs` (changed).

## Non-goals

- N1. The readiness probe starts no harness, runs no agent and changes no routing. Native Windows service packaging falls outside the three Unix/WSL managed units.

## Open questions

- Which account should own the unit where host sync supports both user and system managers? Options are existing per-host deployment owner or a dedicated service account with migrated state. Default is the current unit owner from the deployment inventory.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A serving instance returns ready only with state, adapter, all harness paths and gateway config; absent or malformed values return typed failures without disclosure. | X1 |
| B2 | E2 | Fake host sync records unit and binary versions and fails the rollout on a running but unready instance; restart preserves owned runs. | X2 |
| B3 | E3 | A reachable worker with a missing or stale daemon yields one readiness alert. Recovery clears it and the SSH state is unaffected. | X3 X4 |
