# Repair 1866 on fce5d1654a2997182059e46112a1afb5f25235cc

Source saved for the role commit. The four current findings have implementation and focused checks. The detached check results determine whether the source is ready to commit.

## Files and proof

- `rust/plangraph-cli/src/setup_work_places_mounted.rs` and `rust/plangraph-cli/src/setup_work_places_paths.rs` check the first writable ordered release mount and still validate alternate outputs. The two-mount unit test compares Cargo's ordered selection with synthetic headroom, checks a distinct writer target, rejects an explicit second target while the first is writable, and covers pinned, detached and forbidden mounts.
- `rust/plangraph-cli/src/setup_work_places_mount_tests.rs`, `rust/plangraph-cli/src/setup_work_places_test_fixture.rs` and `rust/plangraph-cli/tests/work_places_setup.rs` exercise real general Apply. A role-free fixture with only legacy Cargo observes the native resolver's missing-drives error, then verifies setup refuses before repairs. The mount control reads back published settings. The interactive legacy readback and earlier placement guards remain covered.
- `rust/plangraph-cli/src/setup_work_places_release.rs` and `rust/plangraph-cli/src/setup_work_places_release_tests.rs` require candidate host binaries, keeper artifacts when selected, controllers, disk hygiene and existing hook coverage. Receipts missing disk hygiene or another marked binary are refused before repairs. The complete producer control runs general Apply with no explicit local Cargo target.
- `rust/plangraph-cli/src/setup_work_places_site_keys.rs` and `rust/plangraph-cli/src/setup_work_places_site_tests.rs` recover past nested array elements. General Apply refuses the malformed work-place assignment before probing packages or creating settings. The unrelated malformed-array control reaches the ordinary file repairs.

## Checks

- `rustfmt --edition 2021 --check --config skip_children=true` on the nine changed files exited 0 with no output.
- `git diff --check` exited 0 with no output. All nine changed Rust files are within the 400-line limit.
- `bash -n reviews/repair-1866-2042/run-checks.sh` exited 0 with no output.
- Offline Cargo metadata confirmed the private `rust/target`. The initial formatter for metadata output exited 127 with `zsh:2: command not found: jq`. Replacing it with `rg` exited 0 and printed the expected `target_directory`.
- `checks.log` records the detached runner. `checks.steps` records individual exit codes and verbatim check summaries. `checks.rc` records the final exit code. Expected selectors cover 7 work-place unit tests, 35 integration tests and 18 executable-fixture guards. Running counts and filter counts come from the resulting logs.
- The tests were written before the fixes. A separate red Cargo replay on the old source was skipped because the private target was cold and the brief required keeping the edited source in place. No Cargo outcome is claimed yet.

## Residual work and proposed documentation

Workstation acceptance is outstanding for new worktrees, caches and build outputs on D: and F:, WSL root usage under 80%, a named refusal when all mounts are below floor, a cleaning record with freed bytes and 15 parallel writer builds. Hand-writer checkout placement still reports `no-placement-reader`.

Proposed replacement text for the release and native paragraph in `docs/setup-components.md` and the corresponding coverage note in `docs/site-config.md`:

> Native writers require configured build mounts. Interactive Cargo can use the legacy target when its configuration permits it. An ordered local release uses the first writable mount with sufficient headroom. Setup checks the explicit Cargo target against the first writable mount and verifies the other writable output paths. Host-sync refuses a fallback build if the selected target differs from the explicit target. The build-host alternative requires a verified receipt with the candidate's host binaries, any selected keeper backup binaries, the controllers, disk hygiene and required hooks.

The existing map fragments cover all affected source and test paths. `commit-message.txt` contains the proposed message and class searches. The role owner handles the commit and orchestrator review.

SKIPPED plangraph:WS-WORK-DRIVES workstation acceptance remains pending
repair-1866-2042 DONE
HEAD: fce5d1654a2997182059e46112a1afb5f25235cc
REVIEW: none
VERDICT: REQUEST_CHANGES
