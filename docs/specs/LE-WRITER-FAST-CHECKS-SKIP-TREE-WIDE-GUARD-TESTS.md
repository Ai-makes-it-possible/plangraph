# LE-WRITER-FAST-CHECKS-SKIP-TREE-WIDE-GUARD-TESTS

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.6 C1, §7, §12 D-z and MAP2-plan-to-keeper.md
base commit: green main containing the bootstrap, or its pushed accepted head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: eb12f6951e43c1c680c507cd94597ca0da212a53d37f7a8d3920976aaa1cf35c
tree SHA-256: 8ee8c053d6f09ed347800de44639fb7eee587d9dc15b837610b35ddf6a3bf98c
evidence_after_deploy: sanitized affected-queue execution receipt with the expected and executed guard IDs

## Objective

Require observed execution of every independently specified tree-wide guard on an affected merge-queue candidate before CI can pass.

## Decision sources

- Accepted plan §3.6 C1, §7 and §12 D-z. MAP2 §1 maps this item and carries the fast-check command receipt incident. R2 "Test selection failure" leaves the historical green/red run IDs unlinked. Attended priorities rank 9 names the omitted node. Plan review r1 and r2 require an independent expected set and actual execution.
- Start on green main once PIPELINE-REVIEW-SLOT-BOOTSTRAP lands, or on its pushed accepted head per D-7251. If the separately running D-z CI-selection fix merges first, replay its actual affected/full matrix before wiring this check. `9fbec5da9` on attended alpha makes merge groups full. Keep that behavior if it lands and exercise the affected branch with the recorded historical fixture. Its Python selector and changed Python tests are pre-freeze evidence. The selection predecessor owns workflow tier changes and their Rust contract tests.
- The base workflow passes merge-group base/head to selection, and the general pytest job chooses its affected branch using the selector's full output. `ci_select/args.rs::Args::candidate` delegates that choice to `ci_select/gate.rs::full_required`. `tools/affected_tests.py::LOCAL_POLICY_TESTS` includes the UTF-8 module but does not guarantee execution of individual nodes on an affected CI shard.

## State and ownership

The Rust guard runner owns one invocation's temporary report and publishes a JSON receipt only after exact comparison. Version 1 records the full base and candidate head, ordered expected node IDs, observed node IDs and outcomes, and process status. Always require `tests/test_spawner_utf8.py::test_spawner_ast`, `tests/test_check_file_size.py::test_malformed_batch_header_refuses`, `tests/test_check_new_code_lang.py::test_rust_crate_passes` and `tests/test_check_changelog_docs.py::test_code_change_without_changelog_fails`. Independently add both `tests/test_spawner_import_guard.py::test_rust_python_has_no_test_dependencies` and `tests/test_spawner_import_guard.py::test_no_bare_python_subprocesses` if either side of the committed base/head diff includes `rust/**/*.rs` or `tests/**/*.py`, including removals and renames. This mirrors the applicability in `tools/affected_tests.py:469–474` and the checked nodes at `tests/test_spawner_import_guard.py:200,373`. The table reads Git paths directly. The Rust fixture uses separate literal expectations for Rust, Python and unrelated changes.

Pytest produces call-result JUnit XML via its existing reporting option. Use xUnit testcase class/name resolution against expected module-qualified IDs, preserving parameter suffixes. Refuse missing, duplicate, skipped, unexpected or failing nodes, malformed XML and nonzero process status. Use standalone explicit node arguments and a fresh report path with sharding, inherited pytest options and outcome retries disabled. Both producer and receipt verifier require the caller's full event head to equal the checked-out commit and the receipt head to equal that same SHA. Also compare the receipt base and validate the expected set again before artifact upload. A retry uses fresh report and receipt paths. A crashed, refused or cancelled probe cannot give the job a pass.

## Call paths

On an affected merge group, the general-pytest job pins checkout and guard verification to the event's `merge_group.base_sha` and `merge_group.head_sha` inputs at `.github/workflows/tests.yml:92–93`. Shard zero runs and verifies the guard receipt using the workflow Python and fleet-helper's `PLANGRAPH_BIN`. Each shard reads the same IDs from `plangraph ci tree-guard-ids` and scopes exact `--deselect=NODE_ID` options in `PYTEST_ADDOPTS` to its regular `python tools/affected_tests.py` invocation only. The wrapper parser at `tools/pgtest.py:435–458` retains its existing arguments. Sibling tests remain eligible. On the guarded path evaluate the existing shard-zero nonempty check after receipt validation and accept a guard-only empty regular selection. Archive only the verified shard-zero receipt.

The compiled `ci select` enables general pytest for an affected merge group even if the diff selects zero suites. The base-pinned `ci gate` independently requires a successful general-pytest result in the affected merge-group path even when the selector emits false or omits pytest (`ci_select/gate.rs:63–79`). Keep the full-suite and trusted full-run reuse paths, the other aggregate requirements, and existing writer fast-check assertions.

## Reuse

Use `rust/plangraph-cli/src/ci_select/command.rs::run` for dispatch, `rust/worker-core/src/host_command.rs` for bounded execution, the installed pytest with the existing tests, and `ci_workflow_rules/pytest_selection.rs::invocation` for the workflow fixture. Parse the bounded xUnit report with `quick-xml` from the existing CLI manifest. Resolve `test_malformed_batch_header_refuses` to the exact top-level node from the checked-in test. Keep class-qualified IDs intact when parsing the report. Keep one expected-set table in the runner. The literal independent set in the test is the oracle.

## Tests

- `tree_guard_affected_merge_queue_requires_each_applicable_node` drives the affected workflow and compiled runner against synthetic Git ranges. Replay the historical AST omission and then omit each other core ID in turn. On separate Rust and Python diffs omit each conditional node in turn. Require refusal for every omission and success only for the corresponding complete passing set.
- `tree_guard_rejects_nonexecuted_duplicate_failed_and_wrong_head` drives the runner with collection-only, empty, skipped, duplicate and failed reports. Pass the receipt verifier a complete passing receipt with identical IDs from a different SHA, then the exact candidate's receipt. Also make the checkout disagree with the event SHA before execution.
- `tree_guard_zero_suite_merge_group_needs_pytest_result` runs the compiled `ci select` on a synthetic affected merge group whose raw suite selection is empty. Run compiled `ci gate` with that result, explicit false and omitted pytest outputs. A skipped or missing pytest job fails in each case and success passes with other required jobs green. The aggregate gate consumes the trusted event argument at `ci_select/command.rs::gate` and applies the merge-group requirement independently of the suite outputs.
- `tree_guard_keeps_full_and_affected_invocations_distinct` uses the real affected wrapper and installed pytest in a synthetic checkout with an explicitly executed guard and a runnable sibling in the same module. Assert the sibling still runs, the guard runs exactly once on shard zero, and a guard-only selection passes. Keep the existing argv fixture for full and affected plumbing and update `test_ci_uses_affected_on_every_non_full_event_and_has_no_nightly_full_run`, including its Postgres controls.

## Non-goals

CI tier decisions, Python selection code, writer receipt schema, fixture porting outside this guard, and acceptance of merely collected tests are outside this item.

## Acceptance

Run the card's `ci_workflow_rules` filter plus the existing unfiltered workflow contract test target after implementation. Replay the historical omission with an external bundle directory supplied to the fixture via argument or environment. The attended CI researcher supplies sanitized event metadata, changed-path list and observed guard IDs. Missing original run linkage is reported in the attached result. Gate paths carry `Gate-Edit: D-7247`. All Python files remain frozen.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (CI guard delivery is independent of the host-profile fixture predecessor)
