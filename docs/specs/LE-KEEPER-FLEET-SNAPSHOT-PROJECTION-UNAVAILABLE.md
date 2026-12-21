# LE-KEEPER-FLEET-SNAPSHOT-PROJECTION-UNAVAILABLE

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-FLEET-SNAPSHOT-PROJECTION-UNAVAILABLE` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. f652f6fe93822b195aec5f3ea2490180e97c29463cd636b6c9c7941ee09fa78d
- tree SHA-256. edafb7c030117b957c5039e9aecb5f6024de45584fc4b0913e2c64801a05f368
- evidence_after_deploy. Name the live cause with redacted observations. After authorized deploy record one hour of the invocation journal, projection health and keeper alert state.

Implementation follows D-7207. The D-7358 valve allows at most ten changed Python lines per pull request and applies only to an approved merge blocker. Any remaining compatibility handoff needs the applicable authorization before implementation.

## Objective

Restore or explicitly disable the live fleet projection and make each outage appear once in the keeper journal and alerts.

## Decision sources

D-5864 records the symptom, not a confirmed cause. `src/plangraph/keeper/snapshot_io.py::_write` catches failures from `src/plangraph/fleet_snapshot.py::load_fleet`. `build_fleet` invokes the Rust `pg-spawnd fleet-snapshot` protocol and maps several causes to one RuntimeError. Check the installed binary, its startup and protocol result, configured bus input, and a redacted response category from the live invocation before proposing a cause-specific fix.

## State and ownership

Use publication-owner state for canonical transitions between healthy, disabled with reason and degraded with reason. Honor ticket ordering from `SnapshotPublication` so a slow stale projection cannot clear a current outage. Publish `fleet_error` and surface one stable keeper finding while degraded. Use the existing alert raise/resolve boundary in `src/plangraph/keeper/store_support.py` under its writer lock, outside projection I/O. Restart reconciles the persisted alert and does not add duplicate open findings.

## Call paths

Drive the production `write_snapshot` path for request and reaper. Bind the native projection reporting through the existing Rust daemon, then retire the Python warning at the cutover. Keep signed snapshot publication and standalone no-host behavior.

## Reuse

Reuse the projection protocol in `rust/pg-spawnd/src/fleet_snapshot.rs` and its detector-specific reason codes after redaction. Reuse existing projection caching for unchanged successful inputs and the keeper alert read path in `store_read.py::_alert_rows`.

## Tests

`same_projection_outage_has_one_log_and_one_keeper_alert` drives three snapshot ticks while down. `recovery_resolves_alert_and_next_outage_logs_once` verifies down, recovery and a second down transition; `stale_projection_result_cannot_replace_newer_health` controls completion order. Assert the base snapshot and signature can still be published and no configuration values enter logs.

## Non-goals

Keep projection read-only and leave keeper snapshots available when fleet data cannot be projected. Preserve fleet payload shape on success.

## Acceptance

Run the card command with the disposable fixture. Require evidence of the first classified cause and the healthy or explicitly disabled end state, one hour of quiet repeated-failure measurements, green CI and one non-writer review.

## Open questions

- Which cause is present on the current keeper? Default proposed: diagnose on the authorized live invocation and repair the identified binary, input or configuration issue. Option: disable the projection with a visible reason if the capability is obsolete or its dependency is intentionally unavailable. Amend the affected file list after the diagnosis if the repair touches a separate owner.
- Do changing degradation causes open new alerts? Default proposed: keep one alert open through a continuous outage and log each classified state change once. Option: resolve the old episode and create a new finding for a changed cause.
