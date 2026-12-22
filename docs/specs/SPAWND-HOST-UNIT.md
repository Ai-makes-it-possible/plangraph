# SPAWND-HOST-UNIT

- plan_source. sb1 item contract from the attended batch order, D-6524, D-6528 and one-door plan v9 step 1. SHA-256 5452e68f4e0ad2dd931749faac0b3bfa72c3bb0065bb24423b10d78e779c7c20
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. 6bc24e9bd9eb0c5af119dc1b4a255b40fca5ece4c8d6ada5729087938fbf3f3f
- tree SHA-256. e6030454710b82d05d8dda1bb0f9cd8fb3ced8098a2c3d1bd3765b2f6e42df19
- evidence_after_deploy. Collect controller-to-SSH readiness on the three registered hosts, one restart reconciliation receipt, per-host unit versions from host sync and a watchdog missing-readiness alert.

## Objective

Install a managed pg-spawnd service on each registered host, verify launch readiness through its serving instance, and keep every plangraph service on the installed file.

Widened by the overseer on 2026-12-22 (batch sh1-1124). On all three hosts `pg-spawnd serve` had run for days from a deleted executable: it was started by hand as a transient unit of the same name, and host sync installed binaries without restarting any service. The restart commands of HOST-SYNC-DRAINS-AND-RESTARTS-PROCESSES-OLDER-THAN-INSTALL existed with no caller.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWND-HOST-UNIT — Install a managed pg-spawnd service on each registered host and verify launch readiness through its serving instance. D-6524, D-6528 and one-door plan v9 step 1

- D1. `deploy/manifest.toml` names `pg-spawnd-serve.service` under its established name for all hosts. The adapter cgroup check, RSS restart and host profile already key on this name (`rust/pg-spawnd/src/adapter_scope.rs`, `serve_rss.rs`, `rust/plangraph-cli/src/host_sync_profile.rs`). The unit reads `plangraph.env` and `hand-writer-reaper.env`, holds no host value and stops with `KillMode=process`. Unit installation stops a transient unit of that name under a `KillMode=process` drop-in, then enables the installed one.
- D2. Add a bounded readiness probe through the live daemon socket. The installed `pg-spawnd ready` client uses a readiness request parameter on the existing health operation. Handle the parameter in Rust and leave the advertised tool metadata and ordinary health reply intact. Verify state access, adapter import, the registered Claude, Codex, AGY and OpenCode executables and usable gateway settings inside the daemon. Return only check names, status and running version.
- D3. Keep SSH reachability and daemon readiness independent. `rust/pg-spawnd/src/worker_liveness.rs::check` collects readiness, and a separate persisted transition in `rust/worker-core/src/worker_host_liveness.rs` deduplicates unavailable, stale and recovery announcements and drains them via its existing `host_link::enqueue_worker_alert`. Preserve SSH placement state and the existing SSH alert stream. Register `pg-spawnd ready` in `capabilities.toml` under its `deploy/systemd/README.md` section.
- D4. `host-sync run` ends every non-configuration cycle, including a deferred one, with one restart step (`rust/plangraph-cli/src/host_sync_release/live_services.rs`). The manifest is its only service list: running user services it names whose unit file is installed. A main process that executes a deleted file, or another copy of a manifest binary than the installed one, goes through `restart_plan.rs` apply. Busy means a live descendant in the service's own control group; a busy service is retried on a later run. `plangraph-keeper.service` is only reported (KEEPER-RESTARTS-ITSELF-AFTER-ITS-RELEASE). Each stale service is printed as `installed, not live: <unit>`; first sightings persist and the run fails after 60 minutes.
- D5. A restarted or running spawner that is not ready, or answers another version, fails the run with an `installed-not-live` finding. The published release is not rolled back: a missing harness or gateway setting is a host fault that a rollback cannot repair.

## State and ownership

The service owns its canonical host state and local transport endpoint. Readiness is side-effect-free and returns typed missing prerequisites. Startup reconciliation runs from persisted records before readiness; roll forward or restore through the existing host-sync release owner. A restart retains ownership and cannot duplicate any active child.

## Call paths

- E1. `rust/pg-spawnd/src/ready.rs` queries the live socket with newline-framed MCP. The daemon answers the health operation's `readiness` argument from `rust/pg-spawnd/src/tools.rs::dispatch`. The Python tool parity fixture remains valid.
- E2. `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs` runs the restart step after each cycle; `units.rs` replaces the transient unit during installation.
- E3. `rust/pg-spawnd/src/worker_liveness.rs` obtains the same readiness result and submits it to the worker-core store. Call the existing outbox producer from worker-core. Keep the public SSH Observation struct unchanged by adding a separate readiness observation method.

## Reuse

- R1. Use `rust/pg-spawnd/src/adapter.rs::command` for matching runtime resolution, `rust/pg-spawnd/src/reconcile_serve.rs::configured` for startup, `rust/plangraph-cli/src/host_sync_release/unit_plan.rs` for installation and `rust/worker-core/src/worker_host_liveness.rs::drain_alerts` for alert delivery.

## Documentation

`deploy/systemd/README.md`, "Installed is what runs", documents the restart step, `pg-spawnd ready` and the alerts. `docs/SPAWNER.md` is at its line headroom and is not changed. One-rule fragments map the new source files to the README.

## Tests

- X1. E1. cargo target pg-spawnd::spawnd_ready::spawnd_ready_checks_actual_launch_environment (`rust/pg-spawnd/tests/spawnd_ready.rs`, new). B1.
- X2. E2. cargo target host_sync_rollout::serve_unit::spawnd_host_unit_rollout_checks_ready and ::spawnd_host_unit_rollout_rejects_an_unready_daemon (`rust/plangraph-cli/tests/host_sync_rollout/serve_unit.rs`, new). B2.
- X3. E3. cargo target pg-spawnd::worker_liveness::spawnd_ready_alerts_on_missing_daemon (`rust/pg-spawnd/tests/worker_liveness.rs`). B3.
- X4. E3. cargo target pg-worker-core::worker_host_liveness::spawnd_ready_outbox_deduplicates_and_recovers. B3.
- X5. E2. cargo target host_sync_rollout::serve_unit::host_sync_restarts_idle_services_on_replaced_files: idle, busy, retried, overdue, Keeper and unmanaged services with replaced running files. B4.
- A restart keeps running seats: the unit and the transient handover use `KillMode=process`, and `serve_tests.rs::startup_reconciles_reused_supervisor_pids_and_saved_exits` covers reconciliation.

## Non-goals

- N1. The readiness probe starts no harness, runs no agent and changes no routing. Native Windows service packaging falls outside the three Unix/WSL managed units.

## Open questions

- Which account should own the unit where host sync supports both user and system managers? Options are existing per-host deployment owner or a dedicated service account with migrated state. Default is the current unit owner from the deployment inventory.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A serving instance returns ready only with state, adapter, all harness paths and gateway config; absent or malformed values return typed failures without disclosure. | X1 |
| B2 | E2 | Host sync replaces the transient unit, logs the spawner version, and fails the run on a running but unready or differently versioned daemon. | X2 |
| B3 | E3 | A reachable worker with a missing or stale daemon yields one readiness alert. Recovery clears it and the SSH state is unaffected. | X3 X4 |
| B4 | E2 | Idle services on replaced files restart, busy ones are retried, Keeper is reported only, and an hour on a replaced file fails the run. | X5 |
