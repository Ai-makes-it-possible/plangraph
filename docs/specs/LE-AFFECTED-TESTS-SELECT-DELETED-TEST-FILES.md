# LE-AFFECTED-TESTS-SELECT-DELETED-TEST-FILES

plan_source: sb35-1111 item contract from attended-impl-1111 on pipeline-plan-1110 orders
base commit: 7b6d3fa19
card SHA-256: 75d52cbc9329d22c882d3adb5b02389bd7e78e82698b09afd3c5776a93ad0ddc
tree SHA-256: 46d9efcddd692ee67cbbb5bef86820bfe42e9913db417e5c21abd95ad380a0e6
evidence_after_deploy: Capture the deleted-path diagnostic and passing affected-test result from a committed-head preflight. Record the AutoOS hook disposition separately.

## Objective

Report deleted test paths in committed-head preflight while running only surviving affected tests.

## Decision sources

`tools/hooks/pre-push:621` prunes lane and receipt refs before the preflight test path. A lane receipt already proves a separate fast-check run. The remaining full preflight invokes the selector in a checkout of the pushed commit (`tools/hooks/pre-push:631`, `tools/preflight.py:681`). `tools/affected_tests.py::select_tests` already drops absent local test leaves and retains surviving consumers of deleted modules. It does not report the deleted leaves. Keep that existing exclusion and prove it through the committed-head path. Add the report to the same preflight, in Rust under D-7207.

## State and ownership

Use the resolved base and head from `rust/plangraph-cli/src/ci_select/preflight_session.rs::Binding::resolve`. Identify test-file deletions between the merge base and pinned head using a NUL-delimited, no-rename Git delta and head-tree existence, equivalent to `git cat-file -e <head>:<path>`. A rename reports its old test path when absent at head. A path restored at head has no deletion notice. Use pytest's test file naming convention, including incident paths outside the normal collection roots. Keep shared fixtures such as conftest on their existing fallback. Distinguish path absence from a Git read error and leave the existing preflight refusal in force for invalid revisions. The report is transient and has no writes to the checkout or Git refs.

## Call paths

The installed hook runs the current pushed-head preflight door. Its existing `preflight-begin` JSON call reaches `rust/plangraph-cli/src/ci_select/preflight_session.rs::begin`. Emit one deterministic stderr line per distinct deleted test path with the literal suffix `deleted, not run`. Use the exact pinned revisions for the notice. The existing preflight binding already resolves those revisions before the selector runs. Keep the first selector output line as plan JSON and the existing AFFECTED status protocol. Verify the normal selector still chooses the changed module's surviving tests; the diagnostic must never stand in for selection or count as a test. Only emit the committed-head notice when the preflight binding resolves a comparison and its checkout revision equals the pinned pushed head. Compare Git trees even if the operator's source checkout still contains the deleted file.

## Reuse

Use existing `Binding::resolve` and the selector's existing branch for deleted tests. Keep the selector's limit, full-suite fallback, and fail-on-unresolved-importers rules. The receipt path keeps its existing division between check production and push verification.

## Tests

- E1, changed file `rust/plangraph-cli/tests/pre_push_open_pr/full_hook.rs`, new test `preflight_reports_deleted_tests_and_selects_live_consumers`. Use the real hook via `rust/plangraph-cli/tests/pre_push_open_pr/full_hook.rs::run_hook`. Its fixture preflight invokes the real binding API and selector with the revisions passed by the hook. Capture pytest's selected filenames in the fixture. Commit a module change, a deleted test and a renamed test; keep a surviving importer and add one restored test path. Assert each eligible deletion line appears once on stderr, the JSON stays parseable, and every explicit test passed to pytest exists at the pushed head. Assert no notice for the restored path. Keep the source checkout on the base while the hook tests the pushed head in a detached worktree. The base lacks the diagnostic.

## Non-goals

Python changes, lane receipt policy, and any change to AutoOS in this repository.

## Acceptance

Run E1 and retain the pushed-head preflight output. Verify the AutoOS selector and hook only if AutoOS still carries them. If active, attach its own deletion and surviving-test proof before closing the cross-repository part.

**Question Q1. Which AutoOS follow-up applies?** Default: have the AutoOS owner inspect its current hook and, if active, approve a scoped Rust change and regression there. Option: record the hook's retirement with the owning commit and close with the plangraph proof. This clone cannot establish the AutoOS disposition.
