# OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION

- plan_source. Item text for `plangraph:OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION` in writer brief fs1-1124, SHA-256 d0de250c4485bcdaae039adf6364c2c32bc8e77d14ccc53180b2581bdfce0f16.
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. 10180321043909356fc145a4a996340e1846f590bcdce5b76149dbe78f862263
- tree SHA-256. ac9bb43e90d542475de4e06572bc44d41d58df4baffd9684ac69e9a7f322460e
- evidence_after_deploy. Journal of pg-oversight.service with a keeper.waiting pass, the host-sync receipt that removed the old unit, one delivered units.service-failed line and the keeper runner heartbeat read by a worker.

## Objective

Run the keeper oversight checks from the installed release in pg-oversight and send their alarms and every failed plangraph unit to the attended session. The Python unit is retired.

## Decision sources

`rust/plangraph-cli/src/main.rs` already maps `oversight-check` to `oversight run --due`, which `deploy/systemd/pg-oversight.service` runs each minute. D-7207 freezes Python. The writer brief chooses: build the missing checks in Rust, then retire the unit. No unit writes the digest files now. Their reader `src/plangraph/keeper/cli_oversight.py::read_digest` serves the hand-run `oversight-audit`, so an audit needs a hand run of the Python `oversight-check --no-alarms --out-dir DIR` first (`docs/setup.md`).

## State and ownership

`rust/plangraph-cli/src/oversight/inbox.rs::Inbox` owns findings. `keeper.waiting` reads the keeper and the local lane refs and writes nothing. The reminder time of a `units.service-failed` or `oversight.keeper-runner` line is part of its finding. Retired unit files are listed in `rust/plangraph-cli/src/deploy_manifest/retired.rs`.

## Call paths

- E1. `keeper.waiting` (keeper, 30 min): alarms, open questions, snapshot, projector watermark, burn index and `origin/lane/` refs. An item is called idle only when its own keeper view confirms it. It ports the rules R3 to R8 of `keeper/oversight.py` and `keeper/oversight_operator.py` that the keeper does not raise itself.
- E2. `units.service-failed` (all hosts, 5 min): timers, services and sockets of `deploy/manifest.toml` against `systemctl --failed`, one urgent line with the error of the failed invocation, at the start and daily.
- E3. `oversight.unit` watches the pg-oversight timer and service on the host itself.
- E4. `oversight.keeper-runner` (worker and WSL hosts, 5 min): the keeper runner heartbeat, so that a runner that no longer starts is reported from another host.
- E5. `plangraph setup apply --component pg-oversight`.

## Reuse

`oversight/checks/units/manager.rs::failed_in_scope`, `oversight/collect.rs::remote_command` and `parse_remote`, `probe.rs::Probe`.

## Tests

- X1. E1, changed. cargo target lib::oversight::checks::waiting::tests::waiting_work_is_reported_and_proven_steps_are_quiet. Asserts B1's observable result.
- X2. E1, changed. cargo target lib::oversight::checks::waiting::tests::scheduled_rules_of_the_retired_check_are_kept. Asserts B1's observable result.
- X3. E1, changed. cargo target lib::oversight::checks::waiting::tests::an_unreadable_view_is_named. Asserts B2's observable result.
- X4. E2, changed. cargo target lib::oversight::checks::units::service_failed::tests::a_failed_manifest_unit_alarms_at_the_start_and_once_a_day. Asserts B3's observable result.
- X5. E3, changed. cargo target lib::oversight::runner_tests::oversight_unit_faults_reach_routing_and_attended_session. Asserts B4's observable result.
- X6. E4, changed. cargo target lib::oversight::checks::units::keeper_runner::tests::a_dead_keeper_runner_is_reported_from_another_host. Asserts B5's observable result.
- X7. E4, changed. cargo target lib::oversight::checks::units::keeper_runner::tests::the_watch_runs_off_the_keeper_and_reaches_the_attended_session. Asserts B5's observable result.
- X8. E5, changed. cargo target setup_contract::setup_oversight_enables_and_starts_installed_units. Asserts B6's observable result.
- X9. E1, changed. cargo target lib::oversight::checks::waiting::tests::an_item_is_called_idle_only_when_the_keeper_confirms_it. Asserts B1's observable result.
- X10. E2, changed. cargo target lib::oversight::checks::units::service_failed::tests::an_unread_cause_does_not_use_up_the_reminder. Asserts B3's observable result.
- X11. E4, changed. cargo target lib::oversight::checks::units::keeper_runner::tests::a_keeper_without_a_route_is_reported. Asserts B5's observable result.
- X12. E1, changed. cargo target lib::oversight::checks::waiting::tests::limits::a_slow_source_does_not_delay_the_item_views. Asserts B2's observable result.
- X13. E1, changed. cargo target lib::oversight::checks::waiting::tests::an_item_view_without_a_time_is_not_read. Asserts B2's observable result.
- X14. E1, changed. cargo target lib::oversight::checks::waiting::tests::a_stored_watermark_alarm_is_dropped_only_by_a_fresh_reading. Asserts B1's observable result.
- X15. E2, changed. cargo target lib::oversight::checks::units::service_failed::tests::a_delivered_cause_keeps_its_daily_rhythm. Asserts B3's observable result.
- X16. E2, changed. cargo target lib::oversight::checks::units::service_failed::tests::slow_reads_stay_inside_the_runner_deadline_and_cost_no_other_unit. Asserts B3's observable result.
- X17. E2, changed. cargo target deploy_manifest::a_missing_checkout_fails_a_unit_that_an_installed_package_would_satisfy. Asserts B3's observable result.

## Non-goals

Deleting the Python oversight modules, the hand-run `oversight-check` and `oversight-audit` verbs and their tests. Tests of the retired unit files are deleted with the units.

## Acceptance

The card check passes. On the keeper host the old timer is gone, pg-oversight.service exits 0 and a failed manifest unit reaches the attended-impl inbox with systemd's result word and exit status or signal number, never a line the unit printed.

| ID | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Waiting, stale and idle work is reported and proven work is quiet. | X1 X2 X9 X14 |
| B2 | E1 | An unreadable view is named and the other findings stay. | X3 X12 X13 |
| B3 | E2 | A failed manifest unit alarms at the start and once a day. | X4 X10 X15 X16 X17 |
| B4 | E3 | A fault of the oversight unit reaches routing and the attended session. | X5 |
| B5 | E4 | A stale or unreadable keeper heartbeat alarms attended-impl and routing from another host. | X6 X7 X11 |
| B6 | E5 | Setup installs, enables and starts the oversight units. | X8 |
