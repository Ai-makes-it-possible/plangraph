# LE-KEEPER-FLEET-SNAPSHOT-PROJECTION-UNAVAILABLE

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-FLEET-SNAPSHOT-PROJECTION-UNAVAILABLE` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. eff1a3a5375c36de9d005091679263c1a98ea4b97ded9ad7a712daa4a15631ff
- tree SHA-256. 05780a9eb90e96fcfa058f024ef47e09d3a594733f161afc47a23ca1d69d3c46
- evidence_after_deploy. Name the live cause with redacted observations. After authorized deploy record one hour of the invocation journal, projection health and keeper alert state.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Restore or explicitly disable the live fleet projection and make each outage appear once in the keeper journal and alerts.

## Decision sources

D-5864 records the symptom, not a confirmed cause. `src/plangraph/keeper/snapshot_io.py::_write` catches failures from `src/plangraph/fleet_snapshot.py::load_fleet`. `build_fleet` invokes the Rust `pg-spawnd fleet-snapshot` protocol and maps several causes to one RuntimeError. Check the installed binary, its startup and protocol result, configured bus input, and a redacted response category from the live invocation before proposing a cause-specific fix.

## State and ownership

Use publication-owner state for canonical transitions between healthy, disabled with reason and degraded with reason. Honor ticket ordering from `SnapshotPublication` so a slow stale projection cannot clear a current outage. Publish `fleet_error` and surface one stable keeper finding while degraded. Settle the alert under the existing writer lock after projection I/O. Raise it with `_alerts_raise_finding(None, code, ...)`. For recovery look up `_alert_row('finding', None, code)`, update only the open row's ID to resolved and emit `_alert_telemetry('alert_cleared', None, code, now)`, following `_watch_merged_open` (`src/plangraph/keeper/store_support.py:241–264`). The global expiration form of `_alerts_resolve` selects by age across codes (lines 305–320). Restart reconciles the persisted alert and does not add duplicate open findings.

## Call paths

Drive the production `write_snapshot` path for request and reaper. Bind the native reporting at daemon construction before the initial snapshot and reaper (`src/plangraph/keeper/daemon.py:123–140`). Retire the Python warning after cutover. Keep signed snapshot publication and standalone no-host behavior.

## Reuse

Reuse the projection protocol in `rust/pg-spawnd/src/fleet_snapshot.rs` and its detector-specific reason codes after redaction. Reuse existing projection caching for unchanged successful inputs and the keeper alert read path in `store_read.py::_alert_rows`.

## Tests

`same_projection_outage_has_one_log_and_one_keeper_alert` drives three snapshot ticks while down. `recovery_resolves_alert_and_next_outage_logs_once` verifies down, recovery and a second down transition; `stale_projection_result_cannot_replace_newer_health` controls completion order. Seed a different open global finding and assert it remains open across fleet recovery. Assert the base snapshot and signature can still be published and no configuration values enter logs.

## Non-goals

Keep projection read-only and leave keeper snapshots available when fleet data cannot be projected. Preserve fleet payload shape on success.

## Acceptance

Run the card command with the disposable fixture. Require evidence of the first classified cause and the healthy or explicitly disabled end state, one hour of quiet repeated-failure measurements, green CI and one non-writer review.

## Open questions

- Which cause is present on the current keeper? Default proposed: diagnose on the authorized live invocation and repair the identified binary, input or configuration issue. Option: disable the projection with a visible reason if the capability is obsolete or its dependency is intentionally unavailable. Amend the affected file list after the diagnosis if the repair touches a separate owner.
- Do changing degradation causes open new alerts? Default proposed: keep one alert open through a continuous outage and log each classified state change once. Option: resolve the old episode and create a new finding for a changed cause.
