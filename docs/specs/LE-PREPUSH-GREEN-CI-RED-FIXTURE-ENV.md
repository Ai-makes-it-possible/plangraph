# LE-PREPUSH-GREEN-CI-RED-FIXTURE-ENV

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C2, §7, §12 D-7251 and MAP2-plan-to-keeper.md
base commit: green main containing HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION, or its pushed head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: f0d6ab2d4fcfc4933be5a5ab882db9c010c41755676143a00b813659a25b9a91
tree SHA-256: 99e5c63745d35bd8733521caa81ee69bed6d4271fc7653ef61e96ffddbb3d552
evidence_after_deploy: worker/CI clean-environment fixture receipt with test names and normalized results

## Objective

Make the host environment and placement fixtures exercise their real entry points with explicit synthetic inputs on worker and CI hosts.

## Decision sources

- Accepted plan §3.6 C2 and §7, MAP2 §1 and §2, attended priorities rank 11, and plan review r1–r3. MAP2 folds the placed-host environment and installed-harness incidents into this key. R2 does not link the historical red and green runs.
- Start the C2/C4 host-sync PR on green main containing the bootstrap and HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION, or on their dependency-closed pushed head per D-7251. The profile producer adds release installation and rollout at `a1b6f8d8c:rust/plangraph-cli/src/host_sync_release/rollout.rs:129`. Main already compares class caps and host/fleet sources in `rust/worker-core/tests/keeper_placement_report.rs:152–189`. Use `57c6da947` to identify missing cases and express them only as Rust assertions around the existing fixture, including class memory defaults, the explicit host-memory override and class invariance. The diff at `57c6da947:rust/worker-core/tests/keeper_placement_report.rs:57,95` is embedded Python.
- Carry the applicable assertions from `a027f7db2` into `rust/plangraph-cli/tests/host_sync_env/profile.rs` on the profile base. Its probe uses the predecessor's `site/host_profile.rs::free_gb`. Provide a test-owned `mountpoint` executable on PATH, an existing temporary directory with `min_free_gb = 0`, and the fixture's injected service manager and child process state. Switch only the mountpoint exit for the missing-mount case.

## State and ownership

A fixture owns its temporary home, generated inventory and tool directory. The placement tests use the disposable Postgres schema allocated by their existing harness and the Cargo-built placement binary. Keep its explicit error/cleanup and schema isolation. Fixture tools are Cargo-built binaries or controlled test doubles, invoked by absolute path or a test-built PATH. Supply tool-absent cases by leaving that directory empty. Run clean and contradictory-host environments as separate child processes. Tear down each child and temporary directory on failure. No process-wide environment mutation or discovery from ambient home.

## Call paths

Drive the Cargo-built `host-sync` binary with a temporary profile, controlled mount provider and injected service manager. Use `keeper_placement_report.rs::fixture` for the seeded Keeper policy projection. The projection deliberately supplies empty process and file inputs (`src/plangraph/keeper/placement_rules_report.py:37–55`). Exercise actual host resolution separately through the placed-host admission fixture at `rust/pg-spawnd/tests/named_host_overflow.rs:50,100`, and harness discovery through the production leg adapter exercised at `tests/test_leg_adapter.py:144–169`.

## Reuse

Use the existing test Python resolver and Postgres harness for required test infrastructure, not an installed project CLI. `keeper_placement_report.rs::assert_class_caps` already compares seeded caps independently of class ordering. Use `pg_worker_core::executable_test_support` for controlled executables and the existing profile resolver and environment snapshot logic. Use the actual build-target and process-environment assertions from the attended fixes.

## Tests

- `host_sync_env_is_hermetic_without_installed_tools` runs the existing host-sync environment CLI with controlled PATH/HOME, first without optional project tools, then with synthetic tools. Assert identical intended output across clean and contaminated parent inputs and verify the missing-tool outcome.
- Extend `keeper_placement_report_reads_seeded_and_overridden_values` using Rust assertions for the missing cases above. Preserve `keeper_placement_reports_observe_auth_transactions_and_empty_host_env` and both precedence/override branches.
- `placed_host_lookup_uses_explicit_inventory_and_refuses_missing_host` extends the existing Rust named-host overflow fixture. Use a matching synthetic registration, an omitted host, and a contradictory ambient registry in isolated children. Assert selected host, typed absence and no child dispatch for absence. Preserve the existing scrub and overflow assertions.
- `installed_harness_discovery_uses_controlled_path_and_refuses_missing_binary` uses the real built-in launch-spec adapter and its host discovery at `src/plangraph/spawner/launch_spec.py:334–345`. The Rust fixture authors the request and owns isolated HOME/PATH and temporary adapter state. Start with an installed synthetic harness returning the synthetic model in the existing discovery format, then remove the executable. Assert rendered launch with the expected harness and a typed missing-harness refusal, using `tests/test_leg_adapter.py:144–169` as the frozen contract control.
- `profile_rollout_reads_the_restarted_process_environment` on the producer base runs the existing rollout CLI with installed and missing-mount controls and checks old/new restarted child facts and generated environment. Removing the synthetic mount provider must reproduce the pre-fix failure. Run clear and poisoned PATH/HOME variants from the same probe inputs.

## Non-goals

Live fleet inventory, new placement policy, a new rollout command and fixture bypasses are outside scope. A missing required Postgres test service is a harness setup result and cannot count as a hermetic pass.

## Acceptance

Run the C2 card checks with disposable Postgres and explicit Cargo-built binaries in both clean and contaminated worker and CI fixture environments. Require matching normal verdicts and distinct missing-host and missing-harness refusals, and attach the executed test names in a sanitized summary. C2 owns the joint PR's `.docs-map` and `docs/host-tools.md` edits and includes C4's receipt documentation there. C4 runs its own digest and replay checks.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: PIPELINE-ROLLOUT-BINARY-DIGEST-READBACK
