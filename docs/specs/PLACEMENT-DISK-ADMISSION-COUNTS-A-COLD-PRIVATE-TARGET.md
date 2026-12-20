# PLACEMENT-DISK-ADMISSION-COUNTS-A-COLD-PRIVATE-TARGET

Outcome. A Unix review launch with configured build mounts uses an isolated Cargo target that its supervisor reclaims.

- plan_source. D-7341 and pipeline-plan-1095, attended round 8 direction SHA-256 66f46ae73e7b6337e6892785bf3cd5a4fc952fb794940f9fa70fff28af57e2d1.
- base commit. 9d4e8d4168124f3c3120e13f758a246486cd5e76
- card SHA-256. 73a95f18448e914f022afb1a74a2d02bedff5f004550099f8eea29b41a14134c
- tree SHA-256. b132a8cada3323223da9ed07bf0317d188789a32cdbd4ff9291e45749c3d8c2b
- evidence_after_deploy. Record a review dry run on a host with configured build mounts and confirm one completed review's supervisor reclaimed its private target.

## Decisions

- D1. Reuse the existing Rust launch adapter placement protocol. Pass a private legacy placement in the adapter process environment and leave the launch runner and its environment builder unchanged.
- D2. Allocate under the canonical run launch directory when Cargo admission's resolver finds build mounts configured in the environment, host registry, or host profile. Keep the existing adapter-selected warm target on hosts without configured mounts. An adapter reply without a Cargo target keeps its existing behavior and releases the reservation.
- D3. The launch adapter removes its temporary pin from the child environment and logs preparation or handoff failures with their cause. The compatibility runner and liveness probes retain main's admission and lease behavior.
- D4. Review r2: superseded by the native launch adapter design. The runner subprocess and its unvalidated explicit-target projection are removed. Writer mount admission needs no new behavior or duplicate test.
- D5. Review r3: answered, runner.py equals main. The 136 GiB fixture only existed on the superseded review base. No Python source or test from main was removed by this PR.
- D6. The prepared launch owns its private target until supervision takes over. A split releases the discarded parent target before it dispatches parts. A rejected start releases the target through the same lease- and identity-checked reclaim path.

## Entry points

- E1. `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch` prepares review and writer launch environments.
- E2. `rust/pg-spawnd/src/review_cargo.rs::finishing` reclaims the prepared target after the supervised group terminates.
- E3. `src/plangraph/spawner/runner.py::SpawnerRunner.spawn` remains the compatibility and probe entry point.
- E4. `rust/pg-spawnd/src/runs.rs::Runs::spawn_using` and retry preparation transfer or discard the prepared review target.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An ordinary review on a mount-configured worker receives a private target in its run scratch, including when only the host profile configures the mounts. | X1 X12 |
| I1 | E2 | A review target in run scratch is reclaimed independently of the harness's environment keys. | X2 X6 |
| S1 | E2 | Relative, external, and redirected target paths are excluded from reclaim. | X3 |
| I2 | E1 | Writer preparation keeps the configured build mount for admission. | X4 |
| B2 | E3 | A compatibility review with an explicit target keeps it and the ordinary implement launch uses the shared lease. | X5 |
| B3 | E1 | An adapter reply with no target succeeds and releases the reserved target. | X7 X10 |
| B4 | E1 | Without configured build mounts, review preparation preserves the adapter's warm target. | X8 |
| I3 | E4 | A split releases the outer target before it prepares parts, and a rejected supervisor start also releases its private target. | X9 X11 |

## Verification

- X1. E1, changed. cargo target pg-spawnd::launch::io::tests::review_request_skips_cargo_admission_with_configured_mount. Asserts B1's observable result.
- X2. E2, changed. cargo target pg-spawnd::review_cargo::tests::reclaims_a_private_target_from_any_review_harness. Asserts I1's observable result.
- X3. E2, changed. cargo target pg-spawnd::review_cargo::tests::rejects_targets_outside_the_review_boundary. Asserts S1's observable result.
- X4. E1, preserved. cargo target pg-spawnd::launch::io::tests::implement_request_keeps_the_build_mount_configuration. Asserts I2's observable result.
- X5. E3, preserved. pytest tests/test_claude_child_env.py::test_cargo_target_and_shared_lease_at_spawn. Asserts B2's observable result.
- X6. E2, changed. cargo target pg-spawnd::runs::review_cargo_tests::native_review_reclaims_its_private_cargo_target_on_success_and_failure. Asserts I1's observable result.
- X7. E1, changed. cargo target pg-spawnd::launch::io::tests::review_request_accepts_an_adapter_reply_without_cargo_target. Asserts B3's observable result.
- X8. E1, changed. cargo target pg-spawnd::launch::io::tests::review_request_without_build_mounts_keeps_the_adapter_target. Asserts B4's observable result.
- X9. E4, changed. cargo target pg-spawnd::runs::review_cargo_tests::split_review_reclaims_the_parent_target_before_preparing_parts. Asserts I3's split result.
- X10. E1, preserved. cargo target pg-spawnd::review_split::tests::executor_tests::split_executor_dry_run_uses_valid_cards_and_returns_full_preview_records. Asserts B3's observable result.
- X11. E4, changed. cargo target pg-spawnd::runs::review_cargo_tests::rejected_review_start_reclaims_the_prepared_cargo_target. Asserts I3's rejected-start result.
- X12. E1, changed. cargo target pg-spawnd::launch::io::tests::review_request_uses_build_mounts_from_the_host_profile. Asserts B1's private target comes from profile-only mount configuration.

## Scope and reuse

- R1. Reuse the existing `cargo_child_env`, Cargo admission mount resolver and placement serialization, review scratch convention, and lease- and identity-checked reclaim function.
- N1. No shared build mount policy, Python source, review harness configuration, or non-Unix supervisor changes.
