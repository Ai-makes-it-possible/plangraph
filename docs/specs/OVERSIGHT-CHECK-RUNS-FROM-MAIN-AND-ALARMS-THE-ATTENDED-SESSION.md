# OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION

plan_source: keeper digest for plangraph:OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION, writer brief fs1-1124
base commit: f8321a75122029dd7e6daf3793fbce4662d71e07
card SHA-256: 428c9f033f8bcc7463a3da34fdee7057e03dcc8d30939f98eb8dd69f09293295
tree SHA-256: 92757714d4305307026f7b97db143049e277ed4ddcae8fedd216d98d2b7f7de9
evidence_after_deploy: Journal of pg-oversight.service with a keeper.waiting pass, the host-sync receipt that removed the old unit, and one delivered units.service-failed line.

## Objective

Run the keeper oversight checks from the installed release in pg-oversight and send their alarms and every failed plangraph unit to the attended session. The Python unit is retired.

## Decision sources

`rust/plangraph-cli/src/main.rs` already maps `oversight-check` to `oversight run --due`, which `deploy/systemd/pg-oversight.service` runs each minute. D-7207 freezes Python. The writer brief chooses: build the missing checks in Rust, then retire the unit. This replaces the earlier design of a separate keeper-digest command; the digest files have no reader in the tree and are dropped.

## State and ownership

`rust/plangraph-cli/src/oversight/inbox.rs::Inbox` owns findings. `keeper.waiting` reads the keeper and writes nothing to it. `units.service-failed` keeps the last reminder time per unit in the check data. Retired unit files are listed in `rust/plangraph-cli/src/deploy_manifest/retired.rs`.

## Call paths

E1 `keeper.waiting` (keeper, 30 min): `GET /v1/alarms`, `/v1/questions?state=open` and `/v1/snapshot`. Stalled and merged-open rows come from the keeper (`src/plangraph/keeper/stall.py`); question deadlines, the 72 h operator window and the operator-step rules are ported from `keeper/oversight.py::r5_windows` and `keeper/oversight_operator.py::r8_operator`. E2 `units.service-failed` (all hosts, 5 min): units of `deploy/manifest.toml` against `systemctl --failed`, one urgent line with the last journal error, at the start and daily. E3 `oversight.unit` watches the pg-oversight timer and service.

## Reuse

`rust/plangraph-cli/src/oversight/checks/units.rs::monitored`, `units/manager.rs::failed_in_scope`, `collect.rs::notify_transitions`, `probe.rs::Probe::http_get`.

## Tests

`waiting_tests.rs::waiting_work_is_reported_and_proven_steps_are_quiet`, `an_unreadable_view_is_named`; `service_failed_tests.rs::a_failed_manifest_unit_alarms_at_the_start_and_once_a_day`; `runner_tests.rs::oversight_unit_faults_reach_routing_and_attended_session`; `tests/setup_contract.rs` for component pg-oversight.

## Non-goals

Deleting the Python oversight modules and their tests. Rules R3, R4 and R7 (covered by other units or retired). A second watcher for a disabled pg-oversight timer beyond the remote heartbeat check `oversight.stale`.

## Acceptance

The card check passes. On the keeper host the old timer is gone, pg-oversight.service exits 0 and a failed manifest unit reaches the attended-impl inbox with its last error line.
