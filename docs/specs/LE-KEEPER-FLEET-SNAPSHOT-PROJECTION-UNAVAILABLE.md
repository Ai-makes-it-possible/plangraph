# LE-KEEPER-FLEET-SNAPSHOT-PROJECTION-UNAVAILABLE

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-FLEET-SNAPSHOT-PROJECTION-UNAVAILABLE` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 92bd2c7231f065701c889c2a57183e0ac78eb8194364679b5f63fe1cf78d6fd5
- tree SHA-256. 3a79facd6a764573407a1b27c0f4da0996ed9f86f20b21352ba41029e98c34aa
- evidence_after_deploy. Name the live cause with redacted observations. After authorized deploy record one hour of the invocation journal, projection health and keeper alert state.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Restore or explicitly disable the live fleet projection and make each outage appear once in the keeper journal and alerts.

## Decision sources

D-5864 records the symptom, not a confirmed cause. `src/plangraph/keeper/snapshot_io.py::_write` catches failures from `src/plangraph/fleet_snapshot.py::load_fleet`. `build_fleet` invokes the Rust `pg-spawnd fleet-snapshot` protocol and maps several causes to one RuntimeError. Check the installed binary, its startup and protocol result, configured bus input, and a redacted response category from the live invocation before proposing a cause-specific fix.

## State and ownership

Use publication-owner state for canonical transitions between healthy, disabled with reason and degraded with reason. Honor ticket ordering from `SnapshotPublication` so a slow stale projection cannot clear a current outage. Publish `fleet_error` and surface one stable keeper finding while degraded. Settle the alert under the existing writer lock after projection I/O. Raise it with `_alerts_raise_finding(None, code, ...)`. For recovery look up `_alert_row('finding', None, code)`, update only the open row's ID to resolved and emit `_alert_telemetry('alert_cleared', None, code, now)`, following `_watch_merged_open` (`src/plangraph/keeper/store_support.py:241–264`). The global expiration form of `_alerts_resolve` selects by age across codes (lines 305–320). Restart reconciles the persisted alert and does not add duplicate open findings.

## Call paths

Drive the production `write_snapshot` path for request and reaper. Install the native `src/plangraph/keeper/snapshot_io.py::_write` reporting callback from the Rust launcher before calling the Python daemon. Both the factory-started reaper and the daemon's explicit initial snapshot can then use the same observer (`src/plangraph/keeper/api.py:813–821` and `src/plangraph/keeper/daemon.py:124–141`). A post-factory instance wrapper would leave a reaper startup window. Retire the Python warning after cutover. Keep signed snapshot publication and standalone no-host behavior.

## Reuse

Use the existing pg-spawnd fleet-snapshot subprocess protocol and its detector reason codes after redaction. The implementation in `rust/pg-spawnd/src/fleet_snapshot.rs` is crate-private and stays behind that command. Reuse existing projection caching for unchanged successful inputs and the keeper alert read path in `src/plangraph/keeper/store_read.py::_alert_rows`.

## Tests

`same_projection_outage_has_one_log_and_one_keeper_alert` drives three snapshot ticks while down. `recovery_resolves_alert_and_next_outage_logs_once` verifies down, recovery and a second down transition; `stale_projection_result_cannot_replace_newer_health` controls completion order. Seed a different open global finding and assert it remains open across fleet recovery. Assert the base snapshot and signature can still be published and no configuration values enter logs.

`initial_fleet_snapshot_uses_native_observer` controls the first reaper tick and explicit startup snapshot to expose an observer installed too late.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `same_projection_outage_has_one_log_and_one_keeper_alert` | `rust/plangraph-cli/tests/keeper_fleet_projection.rs` | new |
| X2 | `recovery_resolves_alert_and_next_outage_logs_once` | `rust/plangraph-cli/tests/keeper_fleet_projection.rs` | new |
| X3 | `stale_projection_result_cannot_replace_newer_health` | `rust/plangraph-cli/tests/keeper_fleet_projection.rs` | new |
| X4 | `initial_fleet_snapshot_uses_native_observer` | `rust/plangraph-cli/tests/keeper_fleet_projection.rs` | new |

## Non-goals

Keep projection read-only and leave keeper snapshots available when fleet data cannot be projected. Preserve fleet payload shape on success.

For mapped documentation, replace the existing snapshot projection and timing prose in `docs/KEEPER.md:547–555` and put additional detail in `docs/keeper-operations.md`. Keep the shared keeper guide at or below its starting line count (994 at this base), including after combining these specs.

## Acceptance

Run the card command with the disposable fixture. Require evidence of the first classified cause and the healthy or explicitly disabled end state, one hour of quiet repeated-failure measurements, green CI and one non-writer review.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which cause is present on the current keeper? Default proposed: diagnose on the authorized live invocation and repair the identified binary, input or configuration issue. Option: disable the projection with a visible reason if the capability is obsolete or its dependency is intentionally unavailable. Amend the affected file list after the diagnosis if the repair touches a separate owner.
- Do changing degradation causes open new alerts? Default proposed: keep one alert open through a continuous outage and log each classified state change once. Option: resolve the old episode and create a new finding for a changed cause.
