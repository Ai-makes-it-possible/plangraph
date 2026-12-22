# LE-CODING-VM-TIMERS-FAIL-UNOWNED

plan_source: keeper digest for plangraph:LE-CODING-VM-TIMERS-FAIL-UNOWNED, writer brief fs1-1124
base commit: f8321a75122029dd7e6daf3793fbce4662d71e07
card SHA-256: e206d03472a82078bb40e2d3f4e491ffd780b33e5f5e3d48a30b8bd5d27599a8
tree SHA-256: fc8f8f6d85532cbaa326bcad5c118944b35d3ecc9f269a6e469e6aa47c628aed
evidence_after_deploy: A day of reconcile, worker liveness and install check readback: success, or a failure line that names the cause and reached the owner.

## Objective

Give the three reported unit paths an owner and a failure that names its cause. The owner gets the line.

## Decision sources

D-7045, D-7047. `rust/plangraph-cli/src/merge_close/busy.rs` (item LE-MERGE-CLOSE-REFRESH-RUNNING-FAILS-UNIT) covers the refresh error of reconcile. `rust/pg-spawnd/src/install_check.rs::execute` already returns a named error on this base. The alarm check of item OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION replaces the earlier `deploy-status --owner` projection.

## State and ownership

A manifest entry owns its `owner` role. Every owner must be a recipient of `units.service-failed`. The worker alert outbox keeps undelivered alerts and quarantines refused ones as before.

## Call paths

E1 reconcile: busy keeper is a counted skip. B1 `pg-spawnd worker-liveness --deliver`: the final error names each alert, the outcome, the exit code of `host-link-deliver` and its last error line. X1 check-install: unchanged.

## Reuse

`rust/plangraph-cli/src/deploy_manifest/mod.rs::Manifest::parse`, the alert outbox and `merge_close/busy.rs`.

## Tests

`service_failed_tests.rs::every_manifest_owner_receives_the_unit_alarm`; `rust/pg-spawnd/tests/worker_liveness.rs::delivery_continues_past_failed_events_and_quarantines_permanent_refusals`.

## Non-goals

A persistent check-install unit. Host readiness (item LE-HOST-READY-REFUSES-DOTTED-LOCAL-HOST-ID-CODING-VM). Keeper-side alert acknowledgement.

## Acceptance

The card check passes and both mapped docs describe the line.
