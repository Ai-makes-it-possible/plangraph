# LE-WRITER-FAST-CHECKS-SKIP-TREE-WIDE-GUARD-TESTS

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C1, §7, §12 D-z and MAP2-plan-to-keeper.md
base commit: main at 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 3bbf029c3bf1c564cf81a763dae7a90de2c52aac78f928d032e06c380e3e806b
tree SHA-256: 454aab72158953046f9a0d488b52e1ad42060d70362719274773357e54e9dc96
evidence_after_deploy: sanitized affected-queue execution receipt with the expected and executed guard IDs

## Objective

Require observed execution of every independently specified tree-wide guard on an affected merge-queue candidate before CI can pass.

## Decision sources

- Accepted plan §3.6 C1, §7 and §12 D-z. MAP2 §1 maps this item and carries the fast-check command receipt incident. R2 "Test selection failure" leaves the historical green/red run IDs unlinked. Attended priorities rank 9 names the omitted node. Plan review r1 and r2 require an independent expected set and actual execution.
- Start on main at the recorded base. If the separately running D-z CI-selection fix merges first, rebase on green main and replay its actual affected/full matrix before wiring this check. Do not select or change CI tiers here. `9fbec5da9` on attended alpha makes merge groups full. Keep that behavior if it lands and exercise the affected branch with the recorded historical fixture. Its Python selector and changed Python tests are pre-freeze evidence. The selection predecessor owns any workflow tier change and its Rust contract tests.
- The base workflow passes merge-group base/head to selection, and the general pytest job chooses its affected branch using the selector's full output. `ci_select/args.rs::Args::candidate` delegates that choice to `ci_select/gate.rs::full_required`. `tools/affected_tests.py::LOCAL_POLICY_TESTS` includes the UTF-8 module but does not guarantee execution of individual nodes on an affected CI shard.

## State and ownership

The Rust guard runner owns one invocation's temporary report and publishes a JSON receipt only after exact comparison. Version 1 has candidate head, ordered expected node IDs, observed node IDs and outcomes, and process status. The initial independently specified set is `tests/test_spawner_utf8.py::test_spawner_ast`, `tests/test_check_file_size.py::test_malformed_batch_header_refuses`, `tests/test_check_new_code_lang.py::test_rust_crate_passes` and `tests/test_check_changelog_docs.py::test_code_change_without_changelog_fails`. Pin those exact IDs in the Rust workflow test using its own literal expectation. Other cases in those modules keep their existing selection.

Pytest produces call-result JUnit XML via its existing reporting option. Use xUnit testcase class/name resolution against expected module-qualified IDs, preserving parameter suffixes. Refuse missing, duplicate, skipped, unexpected or failing nodes, malformed XML and nonzero process status. Use standalone explicit node arguments and a fresh report path with sharding, inherited pytest options, and outcome retries disabled. Archive only the validated receipt. On retry use a new temporary report. A crashed, refused or cancelled probe cannot give the job a pass.

## Call paths

The affected general-pytest workflow's shard zero invokes the guard runner before its affected suite on the exact candidate checkout, with the workflow Python and the `PLANGRAPH_BIN` exported by the existing fleet-helper action. Every affected shard reads the same runner's expected IDs as JSON via `plangraph ci tree-guard-ids` and builds exact `--deselect` arguments for its regular suite, so other cases in the same files remain eligible. The Rust selector enables general pytest for an affected merge group even if diff budgeting selects zero suites. The base-pinned aggregate gate requires successful general pytest on that event even when the selector output is missing or falsely disabled. Keep the full suite's existing selection, all existing aggregate requirements and writer fast-check non-test assertions. Upload the successful shard-zero receipt using the existing workflow artifact step pattern.

## Reuse

Use `rust/plangraph-cli/src/ci_select/command.rs::run` for dispatch, `rust/worker-core/src/host_command.rs` for bounded execution, the installed pytest with the existing tests, and `ci_workflow_rules/pytest_selection.rs::invocation` for the workflow fixture. Parse the bounded xUnit report with `quick-xml` from the existing CLI manifest. Resolve `test_malformed_batch_header_refuses` to the exact top-level node from the checked-in test. Keep class-qualified IDs intact when parsing the report. Keep one expected-set table in the runner. The literal independent set in the test is the oracle.

## Tests

- `tree_guard_affected_merge_queue_requires_omitted_ast` drives the checked-in workflow's affected branch and the compiled guard CLI against a synthetic merge-group base/head and pytest report missing the historical node. Base has no required guard receipt. Success requires actual reported call outcomes for the independently specified nodes.
- `tree_guard_rejects_nonexecuted_duplicate_and_failed_nodes` drives that CLI with collection-only, empty, skipped, duplicate, failure and stale-report fixtures, then the exact passing set.
- `tree_guard_keeps_full_and_affected_invocations_distinct` drives existing workflow command fixtures and asserts one guard invocation on affected shard zero, other shards excluded, full-suite behavior and a required pytest result intact. Update `test_ci_uses_affected_on_every_non_full_event_and_has_no_nightly_full_run` in the same test file for the exact per-node deselection and required merge-group result. Keep its Postgres assertions.

## Non-goals

CI tier decisions, Python selection code, writer receipt schema, fixture porting outside this guard, and acceptance of merely collected tests are outside this item.

## Acceptance

Run the card's `ci_workflow_rules` filter plus the existing unfiltered workflow contract test target after implementation. Replay the historical omission with an external bundle directory supplied to the fixture via argument or environment. The attended CI researcher supplies sanitized event metadata, changed-path list and observed guard IDs. Missing original run linkage is reported in the attached result. Gate paths carry `Gate-Edit: D-7247`. All Python files remain frozen.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (CI guard delivery is independent of the host-profile fixture predecessor)
