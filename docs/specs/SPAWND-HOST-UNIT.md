# SPAWND-HOST-UNIT

- plan_source. sb1 item contract from the attended batch order, D-6524, D-6528 and one-door plan v9 step 1. SHA-256 5452e68f4e0ad2dd931749faac0b3bfa72c3bb0065bb24423b10d78e779c7c20
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. f88aa6954a2ae72ad5fa9bf66d63fac0682d31eb61e6b4bb628840f856460661
- tree SHA-256. 5d8f0c9717674d3e5bfe552a1c656c54ea6495e10a5802240ba8a1b936652711
- evidence_after_deploy. Collect controller-to-SSH readiness on the three registered hosts, one restart reconciliation receipt, per-host unit versions from host sync and a watchdog missing-readiness alert.

## Objective

Install a managed pg-spawnd service on each registered host, verify launch readiness through its serving instance, and keep every plangraph service on the installed file.

Widened by the overseer on 2026-12-22 (batch sh1-1124). On all three hosts `pg-spawnd serve` had run for days from a deleted executable: it was started by hand as a transient unit of the same name, and host sync installed binaries without restarting any service. The restart commands of HOST-SYNC-DRAINS-AND-RESTARTS-PROCESSES-OLDER-THAN-INSTALL existed with no caller.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWND-HOST-UNIT — Install a managed pg-spawnd service on each registered host and verify launch readiness through its serving instance. D-6524, D-6528 and one-door plan v9 step 1

- D1. `deploy/manifest.toml` names `pg-spawnd-serve.service` under its established name for all hosts. The adapter cgroup check, RSS restart and host profile already key on this name (`rust/pg-spawnd/src/adapter_scope.rs`, `serve_rss.rs`, `rust/plangraph-cli/src/host_sync_profile.rs`). The unit reads `plangraph.env` and `hand-writer-reaper.env`, holds no host value and stops with `KillMode=process`. Unit installation stops nothing: it installs, reloads and enables the unit file beside a running transient unit of that name. Before its first change the restart step keeps the running program and saves the transient definition pointed at that copy. Once the daemon is idle it stops the transient unit under a `KillMode=process` drop-in that stays until a stop has succeeded, and starts the installed unit; if no daemon of that unit answers, the previous one runs again. A state that cannot be asked for also brings the previous daemon back; a wait has one deadline of 120 s that all its queries and the start order share, followed by one last reading of at most 5 s, and the installed unit is started with `--no-block` so that only this wait waits for it. The saved definition goes only after the installed daemon has answered ready, and a run killed in between is finished by the next one, which keeps the previous daemon only while its unit is `active` with no queued job. A queued stop is waited for and the previous daemon restored; a queued start or restart of the installed unit is waited for uncancelled, and that daemon stays only if it then answers ready. After a job that ends between the two queries the state is read again, and the installed daemon stays only if its unit is `active` and it answers ready. A rollback therefore finds the previous daemon running, also when the old program performs it.
- D2. Add a bounded readiness probe through the live daemon socket. The installed `pg-spawnd ready` client uses a readiness request parameter on the existing health operation. Handle the parameter in Rust and leave the advertised tool metadata and ordinary health reply intact. Ask inside the daemon with the functions a launch uses: the route adapter and a configured launch adapter (`PG_SPAWND_LAUNCH_CMD`) answer their help, the default launch adapter imports the launch module and refuses an empty request, the gateway client yields its endpoint and a nonblank credential, and the state folder takes a fresh exclusive file that only this check removes. The Claude, Codex, AGY and OpenCode files resolve from `PLANGRAPH_<NAME>_BIN` (absolute after `~`) or `PATH` and must be executable by the daemon's user; the launch resolver itself is Python and has no command that answers without rendering a launch, so this rule is stated a second time until that resolver is ported. The questions to the adapters write no bytecode. The client reaches the daemon through the existing transport with its folder and peer checks, under one deadline. Return only a status, check names and running version; no daemon is the status `absent` with the one check `daemon` `absent`. `--receipt` exits 0 for every printed receipt.
- D3. Keep SSH reachability and daemon readiness independent. `rust/pg-spawnd/src/worker_liveness.rs::check` collects readiness beside the other probes and inside their time window. The readiness exchange has its own time, longer than the daemon's limit for a hung adapter plus the connection. Only SSH exit status 0 with a complete receipt (every check and the version of a daemon that answered, `ready` without a failed check, or `absent` in the form of D2), read by the one parser in `rust/worker-core/src/readiness_receipt.rs` that host sync uses too, sets or clears the daemon state; anything else is a connection fault. One locked write in `rust/worker-core/src/worker_host_liveness.rs` stores the SSH result and the daemon transition, ordered by probe start in nanoseconds, before any alert is queued. A failed delivery goes behind the queued alerts not tried since. It deduplicates unavailable, stale and recovery announcements and drains them via its existing `host_link::enqueue_worker_alert`. Preserve SSH placement state and the existing SSH alert stream. Register `pg-spawnd ready` in `capabilities.d/SPAWND-HOST-UNIT.toml` under its `deploy/systemd/README.md` section.
- D4. `host-sync run` ends every non-configuration cycle, including a deferred one, with one restart step (`rust/plangraph-cli/src/host_sync_release/live_services.rs`). The step runs on every host. Only where `host-sync.env` sets `PLANGRAPH_RESTART_STALE_SERVICES=1` (one computer first) does it restart a service because of a replaced file, replace the transient unit and apply the 60 minute limit; every other host lists such services without failing for them or recording a sighting. A recovery record that exists is finished on every host, also after the setting was taken away. The manifest is its only service list: running user services it names whose unit file is installed. A main process that executes a deleted file, or another copy of a manifest binary than the installed one, goes through `restart_plan.rs` apply. Busy means a live descendant in the service's own control group; a busy service is retried on a later run. `plangraph-keeper.service` is only reported (KEEPER-RESTARTS-ITSELF-AFTER-ITS-RELEASE). Work is read directly before each stop. An executable that cannot be read is not current and fails the run. One service's error does not end the sweep, and the result is written under the rollout lock. A spawner whose enablement cannot be read keeps its first sighting, also when it runs and answers ready. The first rollout runs in the old program; the next timer run does this step. Each stale service is printed as `installed, not live: <unit>`; with the setting, first sightings persist and the run fails after 60 minutes.
- D5. On every host, with or without the restart setting, a restarted or running spawner that is not ready, or answers another version, fails the run with one `installed-not-live` finding that stays open until a passing run. Without the setting nothing is restarted for it, a spawner whose only fault is its replaced executable (`binary` `stale`, every other check `ok`) is listed and is no failure, and a host where the installed unit is not enabled gets no finding for its readiness; `transient`, the state of a hand-started unit of that name, is no enablement. A busy spawner fails the same way; only its restart waits. A spawner enabled with or without `--runtime` that is down fails too. The published release is not rolled back: a missing harness or gateway setting is a host fault that a rollback cannot repair.

## State and ownership

The service owns its canonical host state and local transport endpoint. Readiness is side-effect-free and returns typed missing prerequisites. Startup reconciliation runs from persisted records before readiness; roll forward or restore through the existing host-sync release owner. A restart retains ownership and cannot duplicate any active child.

## Call paths

- E1. `rust/pg-spawnd/src/ready.rs` queries the live socket with newline-framed MCP. The daemon answers the health operation's `readiness` argument from `rust/pg-spawnd/src/tools.rs::dispatch`. The Python tool parity fixture remains valid.
- E2. `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs` runs the restart step after each cycle; `units.rs` enables the installed unit beside a transient one and `live_spawnd.rs` switches.
- E3. `rust/pg-spawnd/src/worker_liveness.rs` obtains the same readiness result and submits it with the SSH observation to the worker-core store. Call the existing outbox producer from worker-core. Keep the public SSH Observation struct unchanged: `observe_host` takes the readiness beside it.

## Reuse

- R1. Use `rust/pg-spawnd/src/adapter.rs::command` for matching runtime resolution, `rust/pg-spawnd/src/reconcile_serve.rs::configured` for startup, `rust/plangraph-cli/src/host_sync_release/unit_plan.rs` for installation and `rust/worker-core/src/worker_host_liveness.rs::drain_alerts` for alert delivery.

## Documentation

`deploy/systemd/README.md`, "Installed is what runs", documents the restart step, `pg-spawnd ready` and the alerts. `docs/SPAWNER.md` is at its line headroom and is not changed. One-rule fragments map the new source files to the README.

## Tests

- X1. E1. cargo target pg-spawnd::spawnd_ready::spawnd_ready_checks_actual_launch_environment (`rust/pg-spawnd/tests/spawnd_ready.rs`, new). B1.
- X2. E2. cargo target host_sync_rollout::serve_unit::spawnd_host_unit_rollout_checks_ready, ::spawnd_host_unit_rollout_rejects_an_unready_daemon, ::spawnd_host_unit_failed_activation_restarts_the_previous_daemon, ::spawnd_host_unit_rollback_leaves_the_previous_daemon_running, ::spawnd_host_unit_silent_replacement_restarts_the_previous_daemon, ::spawnd_host_unit_vanishing_replacement_restarts_the_previous_daemon, ::spawnd_host_unit_failed_stop_keeps_the_seats, ::spawnd_host_unit_unknown_state_restarts_the_previous_daemon, recovery::spawnd_host_unit_waits_for_a_stop_under_way, recovery::spawnd_host_unit_waits_for_a_start_under_way, recovery::spawnd_host_unit_goes_back_after_a_start_that_is_not_ready, recovery::spawnd_host_unit_goes_back_when_the_manager_never_answers, recovery::spawnd_host_unit_restores_after_a_stop_that_ended_between_queries, recovery::spawnd_host_unit_asks_a_start_that_ended_between_queries, recovery::spawnd_host_unit_keeps_a_ready_restart_that_ended_between_queries, limit::spawnd_host_unit_a_start_order_that_never_returns_stops_at_the_limit, limit::spawnd_host_unit_a_reload_that_never_returns_stops_at_the_limit, limit::spawnd_host_unit_reads_once_more_at_the_end_of_the_limit, limit::spawnd_host_unit_a_start_that_never_ends_stops_at_the_limit, limit::spawnd_host_unit_slow_queries_after_the_start_share_the_limit, recovery::spawnd_host_unit_finishes_a_switch_cut_short, recovery::spawnd_host_unit_keeps_the_way_back_until_the_daemon_answers and ::spawnd_host_unit_busy_daemon_waits_and_still_fails_unready (in `rust/plangraph-cli/tests/host_sync_rollout/`, new: `serve_unit.rs`, the `recovery::` tests in `serve_recovery.rs`, the `limit::` tests in `serve_wait.rs`; fake daemon and manager in `serve_fake.rs`). B2.
- X3. E3. cargo target pg-spawnd::worker_liveness::spawnd_ready_alerts_on_missing_daemon (`rust/pg-spawnd/tests/worker_liveness.rs`). B3.
- X4. E3. cargo target pg-worker-core::worker_host_liveness::spawnd_ready_outbox_deduplicates_and_recovers. B3.
- X5. E2. cargo target host_sync_rollout::serve_unit::restart::host_sync_restarts_idle_services_on_replaced_files: idle, busy, retried, overdue, Keeper and unmanaged services with replaced running files; its siblings in `serve_restart.rs` cover work read before each restart, an unreadable executable, a spawner enabled until reboot, one service's error, an unread enablement and the lock held while the result is written; `live_process.rs` covers the control-group rule with a real descendant and `live_limit.rs` the one last reading after a deadline. B4.
- A restart keeps running seats: the unit and the transient handover use `KillMode=process`, the rollout test runs a real seat process, and `serve_tests.rs::startup_reconciles_reused_supervisor_pids_and_saved_exits` covers reconciliation.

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
| B4 | E2 | With the restart setting, idle services on replaced files restart, busy ones are retried, Keeper is reported only, and an hour on a replaced file fails the run. | X5 |
