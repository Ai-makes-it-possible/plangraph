# SPAWND-HOST-UNIT

- plan_source. sb1 item contract from the attended batch order, D-6524, D-6528 and one-door plan v9 step 1. SHA-256 5452e68f4e0ad2dd931749faac0b3bfa72c3bb0065bb24423b10d78e779c7c20
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. a2c33afeb7ec61311a2f19b393307384c4fdab12b2297e49f9e7e5cc43a975e8
- tree SHA-256. d488bc3c32b356a7a8d2ad426cb62e6f380036872fd93f1da1c91ccd1fae94c1
- evidence_after_deploy. Collect controller-to-SSH readiness on the three registered hosts, one restart reconciliation receipt, per-host unit versions from host sync and a watchdog missing-readiness alert.

## Objective

Install a managed pg-spawnd service on each registered host and verify launch readiness through its serving instance.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWND-HOST-UNIT — Install a managed pg-spawnd service on each registered host and verify launch readiness through its serving instance. D-6524, D-6528 and one-door plan v9 step 1

- D1. `deploy/manifest.toml:359` registers the binary without a serve unit. Install the managed unit through the existing release unit plan. Use registered host roles and per-host paths from deploy inventory; keep state and gateway settings in the site's existing private environment mechanism.
- D2. `rust/pg-spawnd/src/serve.rs::run` owns the local daemon. Add a bounded `ready` request through its dispatch, separate from liveness. Verify state access, import the current compatibility adapter using the configured runtime, resolve registered Claude/Codex/AGY/OpenCode executables from the service environment and check that gateway settings are usable. The response contains only check names, status and the running version.
- D3. `rust/plangraph-cli/src/host_sync_release/rollout_health.rs::binary_health` already checks executables. Rollout should verify the actual unit instance and emit installed unit/binary version per host. Alert on unreachable, stale or not-ready daemon via `rust/pg-spawnd/src/worker_liveness.rs` through `deploy/systemd/pg-worker-liveness.service`.

## State and ownership

The service owns its canonical host state and local transport endpoint. Readiness is side-effect-free and returns typed missing prerequisites. Startup reconciliation runs from persisted records before readiness; roll forward or restore through the existing host-sync release owner. A restart retains ownership and cannot duplicate any active child.

## Call paths

- E1. `rust/pg-spawnd/src/serve.rs::SpawndServer` exposes the readiness operation; `rust/pg-spawnd/src/cli.rs::run` provides the CLI to query through the local daemon socket from the configured SSH transport.
- E2. `rust/plangraph-cli/src/host_sync_release/rollout_health.rs` probes version and readiness through `deploy/systemd/pg-spawnd.service` after the unit installation.
- E3. `rust/pg-spawnd/src/worker_liveness.rs` reads the same readiness result and routes an alert when missing.

## Reuse

- R1. Use `rust/pg-spawnd/src/adapter.rs::command` for matching runtime resolution, `rust/pg-spawnd/src/reconcile_serve.rs::configured` for startup, and `rust/plangraph-cli/src/host_sync_release/unit_plan.rs` for managed installation.

## Tests

- X1. E1, changed. cargo target pg-spawnd::serve::tests::spawnd_ready_checks_actual_launch_environment. Asserts B1's required prerequisites.
- X2. E2, changed. cargo target host_sync_rollout::spawnd_host_unit_rollout_checks_ready. Asserts B2's managed rollout and restart proof.
- X3. E3, changed. cargo target pg-spawnd::worker_liveness::tests::spawnd_ready_alerts_on_missing_daemon. Asserts B3's watchdog transitions.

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
| B3 | E3 | One missing daemon yields one watchdog alert; a recovered daemon clears it. | X3 |
