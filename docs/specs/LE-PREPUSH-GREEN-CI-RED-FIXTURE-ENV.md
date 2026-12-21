# LE-PREPUSH-GREEN-CI-RED-FIXTURE-ENV

Make pg-spawnd review fixtures independent of host inventory and installed review CLIs

- plan_source. Supplied plangraph item brief, sb14-1102, ordered 2026-12-21 at 12.33 UTC.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. d6446c5adba8d634c44d6307354e2b64fa158f2699c838a943db9b2cd1ad3b49
- tree SHA-256. f61f204d42abddcda0c2913668d80620f968f9467a0811e7242e198f1251d0e0
- evidence_after_deploy. Record the same target and passing counts under an empty host/tool environment and with synthetic inventory and executable stubs. Retain the two explicit refusal diagnostics.

## Objective

Run the review spawn fixtures with controlled host inventory and review executables while preserving missing-host and missing-tool refusals.

## Decision sources

D-6143, D-6298, D-6502 and D-6504 apply to the fixture gap in the supplied incident. `rust/pg-spawnd/tests/agy_review_spawn.rs::run_review` already creates a temp repo and a reviewer program, and serves with route/launch adapters. Keep that seam and supply its missing placement and discovery inputs explicitly. Coordinate the fixture inventory with the schema in `docs/specs/HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION.md`. Use the existing fixture shape until its dependency lands. `docs/specs/LE-PG-SPAWND-TESTS-FAIL-ON-THE-WORKSTATION-IN-FULL-FAST-CHECK-RUNS.md` owns its distinct readiness, timing and sandbox regressions.

## State and ownership

Each test owns its child environment, socket, temporary inventory and injected test executable paths. Use per-child env setup, retain only build/test infrastructure utilities required by the fixture, and introduce no process-global environment changes. Child lifetime and temp cleanup stay under the fixture guard. Inventory absence, unknown host and missing reviewer are separate inputs.

## Call paths

E1. Drive the actual tools/call review spawn and fixture adapters. E2. Drive host and native-tool refusal through existing CLI integration targets, retaining the before-run-creation assertions. Test both empty and contradictory ambient inventory and reviewers so accidental reads fail.

- E1. Review spawn fixture through tools/call.
- E2. Explicit host and tool refusals.

## Reuse

Use the fixture's existing executable helper and `rust/pg-spawnd/tests/native_tools.rs::native_spawn_refuses_each_missing_tool_before_record_creation`. Use fixtures for host inventory in `rust/pg-spawnd/tests/common/placement.rs`.

## Tests

- X1. E1, changed. `rust/pg-spawnd/tests/agy_review_spawn.rs`, Cargo target `agy_review_spawn::review_kind_spawns_a_stamped_repository_review_and_records_it`. Covers B1. Run with isolated inventory and explicit review stub. Prove a conflicting ambient installation cannot change the result and assert a completed, bound seat.
- X2. E2, changed. `rust/pg-spawnd/tests/native_tools.rs`, Cargo target `native_tools::native_spawn_refuses_each_missing_tool_before_record_creation`. Covers B2. Run from the fixture tool path with an installed-reviewer sentinel outside it. Assert the named missing tool before run/worktree creation.
- X3. E2, new. `rust/pg-spawnd/tests/placement_spawn.rs`, Cargo target `placement_spawn::fixture_unknown_host_is_refused`. Covers B2. With a nonempty isolated inventory, ask for an unknown host also present in ambient fixtures; assert named refusal and no launch.

## Non-goals

Production routing policy, external CLI availability and live fleet inventory are outside this fixture change.

## Acceptance

Run the card target list twice with the two environments described above. Capture target counts and both named negative cases.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture admits the same bound seat under empty and contradictory host environments. | X1 |
| B2 | E2 | Missing review tools and unknown hosts are refused before launch. | X2 X3 |
