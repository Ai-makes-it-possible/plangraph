# PLACEMENT-DISK-ADMISSION-COUNTS-A-COLD-PRIVATE-TARGET

Outcome. A Unix review launch with configured build mounts uses an isolated Cargo target that its supervisor reclaims.

- plan_source. D-7341 and pipeline-plan-1095, attended round 8 direction SHA-256 66f46ae73e7b6337e6892785bf3cd5a4fc952fb794940f9fa70fff28af57e2d1.
- base commit. 9d4e8d4168124f3c3120e13f758a246486cd5e76
- card SHA-256. c67d8d9d7b707576bdf587c73ae0feae527507ee34a8653999327d7e8ac70aff
- tree SHA-256. c5ee145a4cc17eefb05817a1b832cd80a7c0350aa4ec415dd790c5d1e1019c89
- evidence_after_deploy. Record a review dry run on a host with configured build mounts and confirm one completed review's supervisor reclaimed its private target.

## Decisions

- D1. Reuse the existing Rust launch adapter placement protocol. Pass a private legacy placement in the adapter process environment and leave the launch runner and its environment builder unchanged.
- D2. Allocate under the canonical run launch directory with the scratch prefix already recognized by the existing sweep. The running supervisor owns reclaim of the selected target. Optional Claude test setup can select a sibling scratch's target under the same run.
- D3. The launch adapter removes its temporary pin from the child environment and logs preparation or handoff failures with their cause. The compatibility runner and liveness probes retain main's admission and lease behavior.
- D4. Review r2: superseded by the native launch adapter design. The runner subprocess and its unvalidated explicit-target projection are removed. Writer mount admission needs no new behavior or duplicate test.

## Entry points

- E1. `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch` prepares review and writer launch environments.
- E2. `rust/pg-spawnd/src/review_cargo.rs::finishing` reclaims the prepared target after the supervised group terminates.
- E3. `src/plangraph/spawner/runner.py::SpawnerRunner.spawn` remains the compatibility and probe entry point.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An ordinary review on a mount-configured worker receives a private target in its run scratch. | X1 |
| I1 | E2 | A review target in run scratch is reclaimed independently of the harness's environment keys. | X2 X6 |
| S1 | E2 | Relative, external, and redirected target paths are excluded from reclaim. | X3 |
| I2 | E1 | Writer preparation keeps the configured build mount for admission. | X4 |
| B2 | E3 | A compatibility review with an explicit target keeps it and the ordinary implement launch uses the shared lease. | X5 |

## Verification

- X1. E1, changed. cargo target pg-spawnd::launch::io::tests::review_request_skips_cargo_admission_with_configured_mount. Asserts B1's observable result.
- X2. E2, changed. cargo target pg-spawnd::review_cargo::tests::reclaims_a_private_target_from_any_review_harness. Asserts I1's observable result.
- X3. E2, changed. cargo target pg-spawnd::review_cargo::tests::rejects_targets_outside_the_review_boundary. Asserts S1's observable result.
- X4. E1, preserved. cargo target pg-spawnd::launch::io::tests::implement_request_keeps_the_build_mount_configuration. Asserts I2's observable result.
- X5. E3, preserved. pytest tests/test_claude_child_env.py::test_cargo_target_and_shared_lease_at_spawn. Asserts B2's observable result.
- X6. E2, changed. cargo target pg-spawnd::runs::review_cargo_tests::native_review_reclaims_its_private_cargo_target_on_success_and_failure. Asserts I1's observable result.

## Scope and reuse

- R1. Reuse the existing `cargo_child_env`, build placement serialization, review scratch convention, and lease- and identity-checked reclaim function.
- N1. No shared build mount policy, Python source, review harness configuration, or non-Unix supervisor changes.
