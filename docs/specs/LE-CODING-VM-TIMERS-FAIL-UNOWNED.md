# LE-CODING-VM-TIMERS-FAIL-UNOWNED

- plan_source. Item text for `plangraph:LE-CODING-VM-TIMERS-FAIL-UNOWNED` in writer brief fs1-1124, SHA-256 399f1c1ec155eaa1d933d3310fe8ff3e29be304648d7dd4f76b56b5a004b8072.
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. f27a7d6fd6eb18f00e97c7c01fa00629cba7cf97f976cfb04ecd8fb0e8ec06d4
- tree SHA-256. edee294b056a6ddecd278e03a56dd4aabaf460973558d097e113427e3818e064
- evidence_after_deploy. A day of reconcile, worker liveness and install check readback: success, or a failure line that names the cause and reached the owner.

## Objective

Give the three reported unit paths an owner and a failure that names its cause. The owner gets the line.

## Decision sources

D-7045, D-7047. The busy refresh of reconcile is item LE-MERGE-CLOSE-REFRESH-RUNNING-FAILS-UNIT. `rust/pg-spawnd/src/install_check.rs::execute` already returns a named error on this base. The alarm check of item OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION replaces the earlier `deploy-status --owner` projection.

## State and ownership

A manifest entry owns its `owner` role. Every owner is a recipient of `units.service-failed`. The worker alert outbox keeps undelivered alerts and quarantines refused ones.

## Call paths

- E1. `pg-spawnd worker-liveness --deliver`.
- E2. The `units.service-failed` check reads each manifest entry's `owner`.

## Reuse

`rust/plangraph-cli/src/deploy_manifest/mod.rs::Manifest::parse` and the alert outbox.

## Tests

- X1. E1, changed. cargo target worker_liveness::delivery_continues_past_failed_events_and_quarantines_permanent_refusals. Asserts B1's observable result.
- X2. E2, changed. cargo target lib::oversight::checks::units::service_failed::tests::every_manifest_owner_receives_the_unit_alarm. Asserts B2's observable result.
- X3. E1, preserved. cargo target lib::ended_run_processes::processes::tests::a_process_that_ends_during_the_read_is_no_row. Asserts B1's observable result.

## Non-goals

A persistent check-install unit. Host readiness (item LE-HOST-READY-REFUSES-DOTTED-LOCAL-HOST-ID-CODING-VM). Keeper-side alert acknowledgement.

## Acceptance

The card check passes and `docs/host-tools.md` describes the failure line.

| ID | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The final error names each alert, the outcome, the delivery exit code, its last error line and a failed removal or quarantine. | X1 X3 |
| B2 | E2 | Every manifest owner is a recipient of the unit alarm. | X2 |
