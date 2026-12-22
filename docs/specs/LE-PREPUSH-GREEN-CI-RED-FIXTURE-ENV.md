# LE-PREPUSH-GREEN-CI-RED-FIXTURE-ENV

Make pg-spawnd review fixtures independent of host inventory and installed review CLIs

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 8dce43c5a9d4cc5d9c2462e1c10a705c71472e059993b1eb1b22658dd4ec3f3c.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 086338b3372185ba949a6590d7882bce74c0ceb706257009f316f994a9b19e4d
- tree SHA-256. df0fab3ac1cef2470cb21c78d6949778616d8ab154516a1a041229cb2dd08702
- spec format. typed-facts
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

Extract an opt-in inventory and child-environment helper in the file that owns `rust/pg-spawnd/tests/common/placement.rs::configured`. Call it from the existing common fixture and from the agy fixture's own launch command. Include that module in the agy target through the same path-based arrangement used by the placement target. Keep existing fixture constructors compatible. Follow `rust/pg-spawnd/tests/placement_spawn.rs::registered_mimo_diff` for the inventory layout. Set the child `XDG_CONFIG_HOME` to the fixture directory containing `plangraph/hosts.json`. Scope tool availability to the child and neutralize inherited fleet-policy overrides documented in `rust/pg-spawnd/src/host_policy.rs`. Use the existing review-executable stub and the native-tools refusal fixture.

## Tests

- X1. E1, changed. cargo target agy_review_spawn::review_kind_spawns_a_stamped_repository_review_and_records_it. Asserts B1's result. File `rust/pg-spawnd/tests/agy_review_spawn.rs` (changed). Test changed. Run with isolated inventory and explicit review stub. Prove a conflicting ambient installation cannot change the result and assert a completed, bound seat.
- X2. E2, changed. cargo target native_tools::native_spawn_refuses_each_missing_tool_before_record_creation. Asserts B2's result. File `rust/pg-spawnd/tests/native_tools.rs` (changed). Test changed. Run from the fixture tool path with an installed-reviewer sentinel outside it. Assert the named missing tool before run/worktree creation.
- X3. E2, changed. cargo target placement_spawn::fixture_unknown_host_is_refused. Asserts B2's result. File `rust/pg-spawnd/tests/placement_spawn.rs` (changed). Test new. Start the common fixture with nonempty private inventory under its XDG config. Request a host present only in the ambient configuration. Require a named unknown-host refusal and zero launch attempts.

## Non-goals

Production routing policy, external CLI availability and live fleet inventory are outside this fixture change.

## Acceptance

Run the card target list twice with the two environments described above. Capture target counts and both named negative cases.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture admits the same bound seat under empty and contradictory host environments. | X1 |
| B2 | E2 | Missing review tools and unknown hosts are refused before launch. | X2 X3 |
