# WINDOWS-NATIVE-SUPPORT-DISABLED-WSL-ONLY

plan_source: Supplied WINDOWS-NATIVE-SUPPORT-DISABLED-WSL-ONLY digest and corrected D-7219 order.
base commit: 00bd13543
card SHA-256: e9618b8a046278e197f49b2d5a2fbcfb813da564c87e35487f464fc7f0560ee6
tree SHA-256: d6e8d7f7eeb0be46b512a5086d73badb5603c01bb4b4257f191e32135d8be3cb
evidence_after_deploy: Capture one post-merge PR workflow with no Windows job or cross-target step, a green default Linux/WSL run and an owner-authorized opt-in Windows target compile receipt.

## Objective

Remove native Windows from active CI and gate preserved native code behind a default-off feature while keeping WSL as the worker path.

## Decision sources

D-7219 preserves the native implementation while retiring hosted and self-hosted Windows CI jobs and the Windows GNU cross step. At base .github/workflows/tests.yml still contains them. The active selector is Rust in rust/plangraph-cli/src/ci_select/selection.rs and the base compatibility path reads historical tools/ci_select.py from a Git object. That Python selector path is absent in this checkout. This supersedes older CI documentation and tests that require active Windows jobs. Preserve parsing of historical CI receipts in prior-CI replay. Active checks require neither Windows job, cross target nor selection output.

## State and ownership

For each package, gate Windows code and Windows-native tests using the named non-default native-windows feature, propagate the feature explicitly to worker-core, and gate platform-specific dependencies with Cargo target scope plus the opt-in dependency feature. The feature-disabled native Windows build reaches a deliberate diagnostic. Guard non-Windows branches so unsupported native Windows does not accidentally select a WSL or Unix implementation. Preserve default Linux and WSL behavior.

## Call paths

E1 removes both Windows jobs, their gate dependencies and the Windows GNU cross step. Remove the workflow's windows-required output, including its selector declaration and inline producer (tests.yml lines 47 and 135–138), the ci-gate WINDOWS_REQUIRED environment binding and shell consumer (lines 1838 and 1851), and the corresponding active Rust gate payload. Update the CI watcher matrix. E1 waits for the approved frozen-suite migration below. E2 covers tracked platform cfg boundaries in the three crates, including unit and integration tests, same-crate module registrations and manifests. Gate the native registration in rust/worker-core/src/watch.rs:8–10 along with its two Windows files. Keep any portable tests that explicitly exercise the equivalent non-Windows API in their existing scope. E3 documents that placement into Windows hosts uses SSH into WSL. Keep the legacy join regression runner usable under the new feature boundary: rust/plangraph-cli/src/land/join_regressions.rs:17–38 and :69–74 currently run a required ungated Windows cross-check. Default join checks shall run the existing Linux and fixed regression inventory only. An explicit native Windows feature opt-in keeps the historical target list and applies the feature to the affected packages. Leave existing Python manual replay behavior to its owner.

For each mapping below, use the canonical fragment name from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The tree uses the fragment placeholder.

- `rust/plangraph-cli/tests/native_windows_feature.rs -> docs/placement-rules.md`

## Reuse

Reuse the existing workflow parser in rust/plangraph-cli/tests/ci_workflow_rules.rs and the existing Rust CI gate case harness. Keep historical replay support in rust/worker-core/src/windows_ci_commands.rs and the existing replay cases. Switch the real-workflow-coupled positive case at rust/pg-spawnd/tests/windows_ci_commands.rs:24 to representative historical YAML that contains both old jobs, and require the three original command arrays. The unchanged rust/pg-spawnd/tests/ci_merge_policy.rs::full_tier_needs_every_workflow_job derives gate dependencies from current workflow job keys. Run it against the edited workflow as an additional guard. Update its full_tier submodule's assertions that name the removed jobs.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `rust/plangraph-cli/tests/ci_workflow_rules.rs` | changed | `workflow_has_no_active_native_windows_job_or_cross_step` | Parse all jobs and gate dependencies. Assert no Windows runner, Windows target step or required Windows job. Reject any remaining windows-required declaration or inline output, WINDOWS_REQUIRED binding or shell consumer, and either retired job in ci-gate's needs list. Assert Linux jobs still require their existing coverage. |
| X2 | E1 | B1 | `rust/plangraph-cli/src/ci_select/policy_tests.rs` | changed | `gate_requires_active_jobs_without_windows_selection` | Drive the gate with current job data and historic optional Windows rows, plus an actual active-job failure. Verify the active result and compatibility verdict. |
| X3 | E2 | B2 | `rust/plangraph-cli/tests/native_windows_feature.rs` | new | `native_windows_feature_is_opt_in_and_propagated` | Inspect package feature metadata and source coverage, including the watch registration. Bind the native target opt-in success and default refusal to the same feature settings. |
| X4 | E1 | B1 | `rust/pg-spawnd/tests/windows_ci_commands.rs` | changed | `windows_replay_covers_the_spawn_and_worker_core_legs` | Require all three exact command vectors from embedded historical YAML with both Windows jobs. Separately assert the edited current workflow yields the named missing-job refusal. |
| X5 | E1 E2 | B2 | `rust/plangraph-cli/src/land/join_regressions.rs` | changed | `joined_regressions_windows_cross_check_requires_opt_in` | Apply the actual regression plan in default and feature opt-in fixtures. Default schedules no native target. Opt-in supplies the preserved target, packages and feature flags. Both run the existing non-Windows checks. |

## Non-goals

Preserve platform code and historical CI replay. The implementation may change protected workflow files only through the designated CI owner and approved scope.

## Acceptance

Run the card tests. Check the three crates on default Linux/WSL, require the named feature diagnostic for Windows without opt-in, and check the three crates with native-windows enabled on a separately provisioned Windows target. Require a post-merge PR run with no Windows job and no Windows GNU target step. E1 is blocked until a separate owner-authorized Python retirement or port lands, with exact-head CI readback. tests/test_pr887_regressions.py:30 indexes the live Windows job. tests/test_merge_batch_windows.py:15 loads the live workflow and lines 92 and 129 require the historical Windows gate to execute its commands. The cases at lines 115, 124, 191 and 199 exercise earlier returns in tools/merge_batch_plan.py::windows_gate and remain parity checks. The prerequisite preserves unrelated coverage and moves positive replay cases to fixed historical workflow inputs, using Rust equivalents before any deletion-only retirement. This card owns no Python source or test edits and must wait for that prerequisite before any workflow removal. A synthetic historical fixture alone does not clear the live-workflow dependency. The non-GitHub Dell CI helper still provisions and runs a bare Windows GNU check (tools/dell_ci_jobs.py:173 and :189). Before activating the feature boundary, require evidence that this helper is inactive for current work or a separate owner-approved Rust migration with parity for rust/pg-spawnd/tests/toolchain_pin.rs:158–162 and tests/test_dell_ci_run.py:284. Use cargo check with --target x86_64-pc-windows-gnu --all-targets for each affected package, first without the feature to verify the explicit refusal and then with --features native-windows to verify the opt-in.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one plangraph-cli --test ci_workflow_rules workflow_has_no_active_native_windows_job_or_cross_step; one plangraph-cli --lib gate_requires_active_jobs_without_windows_selection; one plangraph-cli --test native_windows_feature native_windows_feature_is_opt_in_and_propagated; one pg-spawnd --test windows_ci_commands windows_replay_covers_the_spawn_and_worker_core_legs; one pg-spawnd --test ci_merge_policy full_tier_needs_every_workflow_job; one plangraph-cli --lib joined_regressions_windows_cross_check_requires_opt_in'
```

## Open questions

- Q1. Which owner-approved prerequisite will retire both frozen live-workflow dependencies? Options: a separate deletion-only retirement after Rust parity or the owning suites' broader Rust port. Default: block E1 until an independently landed and verified prerequisite removes both dependencies.
- Q2. Should independent legacy manual train helpers still reproduce historical Windows jobs? Options: preserve historical replay or retire the manual helper in its separate owner lane. Default: preserve historical replay and remove active requirements only.
