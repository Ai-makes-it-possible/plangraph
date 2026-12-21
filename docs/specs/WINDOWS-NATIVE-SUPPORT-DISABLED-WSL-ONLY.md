# WINDOWS-NATIVE-SUPPORT-DISABLED-WSL-ONLY

plan_source: Supplied WINDOWS-NATIVE-SUPPORT-DISABLED-WSL-ONLY digest and corrected D-7219 order.
base commit: 00bd13543
card SHA-256: 546fb680b6b9b41cd17cb9e0a39012cfd6fa09f49e6f47d859113be24f4843cf
tree SHA-256: eea893fff415a7acd1e0bfc1af5cde28f5f91f16749e15265dbccb9e96fe2b80
evidence_after_deploy: Capture one post-merge PR workflow with no Windows job or cross-target step, a green default Linux/WSL run and an owner-authorized opt-in Windows target compile receipt.

## Objective

Remove native Windows from active CI and gate preserved native code behind a default-off feature while keeping WSL as the worker path.

## Decision sources

D-7219 preserves the native implementation while retiring hosted and self-hosted Windows CI jobs and the Windows GNU cross step. At base .github/workflows/tests.yml still contains them. The active selector is Rust in rust/plangraph-cli/src/ci_select/selection.rs and the base compatibility path reads historical tools/ci_select.py from a Git object. That Python selector path is absent in this checkout. This supersedes older CI documentation and tests that require active Windows jobs. Preserve parsing of historical CI receipts in prior-CI replay. Active checks require neither Windows job, cross target nor selection output.

## State and ownership

For each package, gate Windows code and Windows-native tests using the named non-default native-windows feature, propagate the feature explicitly to worker-core, and gate platform-specific dependencies with Cargo target scope plus the opt-in dependency feature. The feature-disabled native Windows build reaches a deliberate diagnostic. Guard non-Windows branches so unsupported native Windows does not accidentally select a WSL or Unix implementation. Preserve default Linux and WSL behavior.

## Call paths

E1 covers the actual workflow's selection, jobs, gate needs, and CI watcher matrix, with CI editing authority for that later implementation. E2 covers tracked platform cfg boundaries in the three crates, including unit and integration tests, same-crate module registrations and manifests. E3 documents that placement into Windows hosts uses SSH into WSL. Legacy manual train helpers still contain Windows replay references, which remain historical unless their owner approves a separate removal.

For each mapping below, use the canonical fragment name from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The tree uses the fragment placeholder.

- `rust/plangraph-cli/tests/native_windows_feature.rs -> docs/placement-rules.md`

## Reuse

Reuse the existing workflow parser in rust/plangraph-cli/tests/ci_workflow_rules.rs and the existing Rust CI gate case harness. Keep the historical Windows replay fixtures for old workflow rows. The workflow inventory includes executable test contracts, not just runner strings.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `rust/plangraph-cli/tests/ci_workflow_rules.rs` | changed | `workflow_has_no_active_native_windows_job_or_cross_step` | Parse all jobs and gate dependencies. Assert no Windows runner, Windows target step or required Windows job. Assert Linux jobs still require their existing coverage. |
| X2 | E1 | B1 | `rust/plangraph-cli/src/ci_select/policy_tests.rs` | changed | `gate_requires_active_jobs_without_windows_selection` | Drive the gate with current job data and historic optional Windows rows, plus an actual active-job failure. Verify the active result and compatibility verdict. |
| X3 | E2 | B2 | `rust/plangraph-cli/tests/native_windows_feature.rs` | new | `native_windows_feature_is_opt_in_and_propagated` | Inspect package feature metadata and source coverage, then bind the documented native target opt-in success and default refusal to the same feature settings. |

## Non-goals

Preserve platform code and historical CI replay. The implementation may change protected workflow files only through the designated CI owner and approved scope.

## Acceptance

Run the card tests. Check the three crates on default Linux/WSL, require the named feature diagnostic for Windows without opt-in, and check the three crates with native-windows enabled on a separately provisioned Windows target. Require a post-merge PR run with no Windows job and no Windows GNU target step. The frozen Python live workflow assertion in tests/test_pr887_regressions.py still indexes the removed job at base; its Rust-equivalent coverage and owner-approved retirement must be coordinated before removing the job. Use cargo check with --target x86_64-pc-windows-gnu --all-targets for each affected package, first without the feature to verify the explicit refusal and then with --features native-windows to verify the opt-in.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one plangraph-cli --test ci_workflow_rules workflow_has_no_active_native_windows_job_or_cross_step; one plangraph-cli --lib gate_requires_active_jobs_without_windows_selection; one plangraph-cli --test native_windows_feature native_windows_feature_is_opt_in_and_propagated'
```

## Open questions

- Q1. How should the frozen Python workflow assertion be retired? Options: a separately approved deletion-only migration with Rust parity, or keep workflow changes blocked until that suite's owner ports it. Default: land equivalent Rust coverage and obtain the suite owner's deletion-only cutover approval in the same rollout.
- Q2. Should independent legacy manual train helpers still reproduce historical Windows jobs? Options: preserve historical replay or retire the manual helper in its separate owner lane. Default: preserve historical replay and remove active requirements only.
