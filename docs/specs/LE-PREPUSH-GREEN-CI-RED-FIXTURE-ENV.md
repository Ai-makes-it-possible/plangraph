# LE-PREPUSH-GREEN-CI-RED-FIXTURE-ENV

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C2, §7, §12 D-7251 and MAP2-plan-to-keeper.md
base commit: green main containing HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION, or its pushed head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: d92a2a88691eb6220a41ca687134ef905d462472f02c310273a57b8996b09bfb
tree SHA-256: 15ba4aa3c6f6296d3b08bff873945e1bc42b836eba5fa05ab998929951b05146
evidence_after_deploy: worker/CI clean-environment fixture receipt with test names and normalized results

## Objective

Make the host environment and placement fixtures exercise their real entry points with explicit synthetic inputs on worker and CI hosts.

## Decision sources

- Accepted plan §3.6 C2 and §7, MAP2 §1 and §2, attended priorities rank 11, and plan review r1–r3. MAP2 folds the placed-host environment and installed-harness incidents into this key. R2 does not link the historical red and green runs.
- Start the C2/C4 host-sync PR on green main containing the bootstrap and HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION, or on their dependency-closed pushed head per D-7251. The profile producer adds release installation and rollout at `a1b6f8d8c:rust/plangraph-cli/src/host_sync_release/rollout.rs:129`. Main already compares class caps and host/fleet sources in `rust/worker-core/tests/keeper_placement_report.rs:152–189`. Use `57c6da947` to identify missing cases and express them only as Rust assertions around the existing fixture, including class memory defaults, the explicit host-memory override and class invariance. The diff at `57c6da947:rust/worker-core/tests/keeper_placement_report.rs:57,95` is embedded Python.
- Pin the fixture's probe on the actual C2/C4 starting head. The producer revision `a1b6f8d8c:rust/plangraph-cli/src/host_sync_profile.rs:128–137,274–284` uses `site/host_profile.rs:33–47`, which invokes `mountpoint -q -- PATH` only with a WSL declaration. Its original fixture at `a1b6f8d8c:rust/plangraph-cli/tests/host_sync_env/profile.rs:11–18` omits that field. On this probe revision, set `wsl.vhdx` and `wsl.task` to synthetic values, use an existing temporary directory and `min_free_gb = 0`, and assert a test-owned `mountpoint` executable receives the exact path. Use exit 0 for mounted and exit 1 for unmounted. On a head containing the later `a027f7db2` probe, `site/host_profile.rs:24–26` calls `Drive::local_free_gb`, which reads actual Linux mountinfo (`rust/worker-core/src/host_profile/drive_policy.rs:26–41` and `rust/worker-core/src/reap_journal.rs:262–274`, both at that revision). Use the process's root mount read-only for the mounted case and an existing non-mount temporary directory for the unmounted case. Keep generated files under fixture HOME and use the attended fix for its environment assertions. Record the starting SHA and which probe the fixture exercised.

## State and ownership

A fixture owns its temporary home, generated inventory and tool directory. The placement tests use the disposable Postgres schema allocated by their existing harness and the Cargo-built placement binary. Keep its explicit error/cleanup and schema isolation. Fixture tools are Cargo-built binaries or controlled test doubles, invoked by absolute path or a test-built PATH. Supply tool-absent cases by leaving that directory empty. Run clean and contradictory-host environments as separate child processes. Tear down each child and temporary directory on failure. No process-wide environment mutation or discovery from ambient home.

## Call paths

Drive the Cargo-built `host-sync` binary through `--install-host-profile` with a temporary profile, the pinned mount probe and injected service manager. Use `keeper_placement_report.rs::fixture` for the seeded Keeper policy projection, which supplies empty process and file inputs (`src/plangraph/keeper/placement_rules_report.py:37–55`). Drive actual review-workspace admission with the existing `python3 -m plangraph.spawner.cli spawn` entry (`src/plangraph/spawner/cli.py:274,766`). The local registration check is `src/plangraph/spawner/seat_spawn.py:269–279,309,327–341` and the ready-row guard is `:412–418`. Drive harness discovery separately through the production leg adapter exercised at `tests/test_leg_adapter.py:144–169`.

## Reuse

Use the existing test Python resolver and Postgres harness for required test infrastructure, not an installed project CLI. `keeper_placement_report.rs::assert_class_caps` already compares seeded caps independently of class ordering. Use `pg_worker_core::executable_test_support` for controlled executables and the existing profile resolver and environment snapshot logic. Use the actual build-target and process-environment assertions from the attended fixes.

## Tests

- `host_sync_env_is_hermetic_without_installed_tools` runs the existing host-sync environment CLI with controlled PATH/HOME, first without optional project tools, then with synthetic tools. Assert identical intended output across clean and contaminated parent inputs and verify the missing-tool outcome.
- Extend `keeper_placement_report_reads_seeded_and_overridden_values` using Rust assertions for the missing cases above. Preserve `keeper_placement_reports_observe_auth_transactions_and_empty_host_env` and both precedence/override branches.
- `placed_host_lookup_uses_explicit_inventory_and_refuses_missing_host` extends the Rust named-host overflow tests. Use a synthetic review workspace, clean exact-head Git range, explicit host inventory and ready facts. Drive the spawn entry with a registered placed worker, then omit that placed worker while leaving its positive readiness record in place. Assert the selected host in the first case and the registration refusal before local or remote transport in the second. Repeat with contradictory ambient inventory in an isolated child. Drive the remote ready-row guard with the unchanged `test_build_review_refuses_remote_orchestration_route` at `tests/test_admission_overflow.py:696–711`, which makes the ready worker ineligible and asserts zero transport. A host absent from the admission registry cannot become a remote candidate from its readiness file alone: `overflow.py:86–97,424–447` projects candidates from that very registry, as does `src/plangraph/fleet_sync/genconfig.py:40–49,74–86`. Also leave readiness for a removed remote in the Rust fixture and assert it produces no candidate or transport. Preserve the existing source-scrub and resolved-host transport tests (`rust/pg-spawnd/tests/named_host_overflow.rs:50,100,146`).
- `installed_harness_discovery_uses_controlled_path_and_refuses_missing_binary` uses the real built-in launch-spec adapter and its host discovery at `src/plangraph/spawner/launch_spec.py:334–345`. The Rust fixture authors the request and owns isolated HOME/PATH and temporary adapter state. Start with an installed synthetic harness returning the synthetic model in the existing discovery format, then remove the executable. Assert rendered launch with the expected harness and a typed missing-harness refusal, using `tests/test_leg_adapter.py:144–169` as the frozen contract control.
- `profile_rollout_reads_the_restarted_process_environment` drives `host-sync --install-host-profile` through the mounted branch. Assert generated mount and build-target values and readback from the correct restarted child. `profile_rollout_reports_unmounted_drive` drives the same CLI with the missing-mount control above. Assert that the drive is absent from generated mount values, the specific WSL-unmounted drift appears and the CLI exits nonzero. On the earlier probe, also assert the mock was called in both cases so the original fixture without WSL fails. Run each with clean and contaminated parent inputs while keeping the fixture's own HOME and executable resolution fixed.

Review r2 C2 remote-unregistered subcase rejected for a production-config fixture. `src/plangraph/spawner/overflow.py:86–97,424–447` permits readiness to annotate only registry-projected routes. The removed-remote test and the unchanged ready-but-ineligible remote test above exercise those two boundaries without a mock route producer.

## Non-goals

Live fleet inventory, new placement policy, a new rollout command and fixture bypasses are outside scope. A missing required Postgres test service is a harness setup result and cannot count as a hermetic pass.

## Acceptance

Run the C2 card checks with disposable Postgres and explicit Cargo-built binaries in both clean and contaminated worker and CI fixture environments. Require matching normal verdicts and distinct missing-host and missing-harness refusals, and attach the executed test names in a sanitized summary. C2 owns the joint PR's `.docs-map` and `docs/host-tools.md` edits and includes C4's receipt and per-host backup mode documentation there. C4 runs its own digest and replay checks across both backup modes.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: PIPELINE-ROLLOUT-BINARY-DIGEST-READBACK
