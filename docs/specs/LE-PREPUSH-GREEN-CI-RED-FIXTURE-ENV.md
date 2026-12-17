# LE-PREPUSH-GREEN-CI-RED-FIXTURE-ENV

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C2, §7, §12 D-7251 and MAP2-plan-to-keeper.md
base commit: green main containing HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION, or its pushed head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 34c23c0b9eb3450167a57dd9b089acb8a34d34ad2c3077a09a45f3b72e3bb268
tree SHA-256: 49dcba98549abe67e7bb386e46a67c86f4522f6b9d8f9afc8f6d9243a3fd80bd
evidence_after_deploy: worker/CI clean-environment fixture receipt with test names and normalized results

## Objective

Make the host environment and placement fixtures exercise their real entry points with explicit synthetic inputs on worker and CI hosts.

## Decision sources

- Accepted plan §3.6 C2 and §7, MAP2 §1 and §2, attended priorities rank 11, and plan review r1–r3. MAP2 folds the placed-host environment and installed-harness incidents into this key. R2 does not link the historical red and green runs.
- Starting base is green main after HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION lands. Under D-7251, use that item's pushed predecessor head if the fixture writer starts earlier. No pushed head containing the inspected profile rollout was visible at spec time. `57c6da947` on attended alpha supplies synthetic-ID assertions. Cherry-pick its Rust assertion changes where absent, leaving frozen Python untouched. `a027f7db2` updates the profile-rollout test that belongs to HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION (`a1b6f8d8c` on attended alpha). Main has `site/host_profile.rs::run` and `tests/site_host_profile.rs`, but lacks the rollout door and its fixture. Carry the useful `a027f7db2` assertions forward in `rust/plangraph-cli/tests/host_sync_env/profile.rs` on the producer base. Its host mount and free-space probe are still ambient, so replace those inputs with a test-owned mounted-state/space provider using the profile's existing probe seam. On the predecessor, `site/host_profile.rs::free_gb` runs `mountpoint` through PATH for a configured WSL drive and measures the declared directory. Supply a fixture-owned `mountpoint` executable, an existing temporary directory with `min_free_gb = 0`, and the fixture's already injected `systemctl` and child process state. Switch the mountpoint exit in the negative case. This uses the production CLI without modifying the probe or requiring a mounted host drive.

## State and ownership

A fixture owns its temporary home, generated inventory and tool directory. The placement tests use the disposable Postgres schema allocated by their existing harness and the Cargo-built placement binary. Keep its explicit error/cleanup and schema isolation. Fixture tools are Cargo-built binaries or controlled test doubles, invoked by absolute path or a test-built PATH. Supply tool-absent cases by leaving that directory empty. Run clean and contradictory-host environments as separate child processes. Tear down each child and temporary directory on failure. No process-wide environment mutation or discovery from ambient home.

## Call paths

Drive the installed `host-sync` binary from Cargo and a declared temporary profile or configuration through `host_sync_env.rs::install`. Drive the actual Keeper placement report path through `keeper_placement_report.rs::fixture`, with seeded policy and host overrides. Preserve distinct no-tool and no-inventory coverage. For the rollout fixture on its predecessor base, verify the restarted process's environment using the synthetic mount provider and injected service manager. Keep a negative no-tool report, a present synthetic tool, no inventory, and a conflicting ambient inventory.

## Reuse

Use the existing test Python resolver and Postgres harness for required test infrastructure, not an installed project CLI. `keeper_placement_report.rs::assert_class_caps` already compares seeded caps independently of class ordering. Use `pg_worker_core::executable_test_support` for controlled executables and the existing profile resolver and environment snapshot logic. Use the actual build-target and process-environment assertions from the attended fixes.

## Tests

- `host_sync_env_is_hermetic_without_installed_tools` runs the existing host-sync environment CLI with controlled PATH/HOME, first without optional project tools, then with synthetic tools. Assert identical intended output across clean and contaminated parent inputs and verify the missing-tool outcome.
- `keeper_placement_report_is_hermetic_without_fleet_inventory` runs the production report using explicit synthetic IDs and the Cargo-built placement binary. Poison process and file-based inventory in a separate run and compare the normalized results. Preserve `keeper_placement_reports_observe_auth_transactions_and_empty_host_env` and both precedence/override branches.
- `profile_rollout_reads_the_restarted_process_environment` on the producer base runs the existing rollout CLI with installed and missing-mount controls and checks old/new restarted child facts and generated environment. Removing the synthetic mount provider must reproduce the pre-fix failure. Run clear and poisoned PATH/HOME variants from the same probe inputs.

## Non-goals

Live fleet inventory, new placement policy, a new rollout command and fixture bypasses are outside scope. A missing required Postgres test service is a harness setup result and cannot count as a hermetic pass.

## Acceptance

Run the card checks once with the approved disposable Postgres fixture and explicit Cargo-built binaries. Repeat the two named hermetic paths in the worker and hosted-CI fixture environments. Require matching fixture verdicts and executed test names. Attach a sanitized before/after summary. Any Python deletion or legal one-line replacement carries `Python-Edit: D-7250`. Preserve the existing embedded bridge and write new test logic in Rust.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (host-profile rollout fixture has a separate predecessor)
