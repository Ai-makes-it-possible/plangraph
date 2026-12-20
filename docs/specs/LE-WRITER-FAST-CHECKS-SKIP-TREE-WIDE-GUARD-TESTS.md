# LE-WRITER-FAST-CHECKS-SKIP-TREE-WIDE-GUARD-TESTS

- plan_source. Keeper item and C1 of the accepted 2026-12-17 pipeline plan, imported with its plan/design review corrections from `worktree-pipeline-plan-1074` at `83867374a`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `ac9e9cccae474348c0805e5eb6567b8ca22c30a7ad05ada6e27523de257def83`.
- tree SHA-256. `2f7b0ae14513a576f7c3704feee712e73603175935a3ad64c1fc19467db54653`.
- evidence_after_deploy. Archive sanitized expected and observed node IDs with exact event base/head, plus a replay of the original omission fixture and successful affected PR and full merge-group receipts.

## Objective

Require observed execution of every independently specified tree-wide guard before affected CI or a full merge-queue candidate can pass.

## Decision sources

- Accepted plan C1 (§3.6, §7 and §12 D-z), MAP2 §1 and the supplied keeper digest. The original review identifies the omitted AST node and leaves the historical green/red run linkage unresolved. D-6881 confirms priority and separate train failures. D-7072 records the related seam-guard incident in another project and supplies no plangraph CI authority. Retain the import's design corrections on independent expected-set ownership, execution proof, trusted event binding, an empty selection and preserving sibling tests.
- D-7266 and D-7267 make GitHub merge queue the current path. At this base merge_group explicitly selects full and fails on an affected tier (.github/workflows/tests.yml:135–143, :1753–1759). Apply mandatory checks to that full queue run and the affected code PR path. Replay the old affected-queue incident synthetically without enabling that tier. Keep the text-only route unchanged. The item lists PIPELINE-REVIEW-SLOT-BOOTSTRAP done. The older D-7251 stacking note is historical here.
- The general pytest workflow chooses its affected or full branch at .github/workflows/tests.yml:582–591. tools/affected_tests.py::LOCAL_POLICY_TESTS prioritizes modules and cannot prove individual node execution.

## State and ownership

The Rust runner owns fresh temporary report and receipt paths. Its version 1 JSON receipt records exact event base and head, ordered expected node IDs, observed IDs and call outcomes and subprocess status. Independently require `tests/test_spawner_utf8.py::test_spawner_ast`, `tests/test_check_file_size.py::test_malformed_batch_header_refuses`, `tests/test_check_new_code_lang.py::test_rust_crate_passes` and `tests/test_check_changelog_docs.py::test_code_change_without_changelog_fails`. When the old or new path of any diff entry is Rust source under rust/ or Python test source under tests/, also require `tests/test_spawner_import_guard.py::test_rust_python_has_no_test_dependencies` and `tests/test_spawner_import_guard.py::test_no_bare_python_subprocesses`. This matches the trigger at tools/affected_tests.py:451–459; check node definitions at tests/test_spawner_import_guard.py:200 and :373. Use a NUL-delimited pinned Git diff and consider both rename sides, including deletes. The Rust fixtures hold a separate literal oracle.

Run explicit node arguments with a fresh JUnit XML report, no sharding, inherited pytest options or outcome retries. Use pytest's existing call-result reporting. Resolve fully qualified xUnit class/name pairs against expected node IDs, preserving suffixes. Require the producer and verifier to independently check the full event head against the checked-out commit and the receipt against the exact head and base. Reject missing, duplicate, unexpected, skipped, collection-only, failed or malformed reports, a nonzero exit and stale or missing receipts. Bound report size. Cancelled or crashed probes never publish pass evidence.

## Call paths

On an affected code PR and each full merge_group, general pytest shard zero runs and verifies the guard set with the workflow Python and the fleet-helper binary on the exact tested Git object. For PRs use the actual candidate checked out by the job, never a different source-head object; take merge-group base/head from the event. Each regular shard reads the same IDs and applies exact `--deselect=NODE_ID` options only to its own invocation. Preserve all sibling tests and Postgres separation. A guard-only affected selection can pass with the verified shard-zero receipt. Upload only the verified receipt. Keep existing full selection and trusted reuse policy intact. The base-pinned aggregate independently requires a passing general-pytest job for the eligible event even if selector outputs are false or absent. Preserve mandatory full queue coverage.

## Reuse

Use rust/plangraph-cli/src/ci_select/command.rs::run, the worker's bounded subprocess capture, existing pytest report support and quick-xml from rust/plangraph-cli/Cargo.toml. Reuse the workflow invocation fixture in rust/plangraph-cli/tests/ci_workflow_rules/pytest_selection.rs. Keep the expected-set table in Rust and in the independent fixture oracle only. D-7207 keeps workflows' existing Python selector and tests frozen.

## Tests

- `tree_guard_affected_merge_queue_requires_each_applicable_node` replays the historical affected queue scenario without promoting it to a live tier. Drive the compiled runner with one omission at a time across core and conditional sets with unrelated, Rust and Python changes. Only exact complete passing sets meet the guard.
- `tree_guard_rejects_nonexecuted_duplicate_failed_and_wrong_head` drives the runner and receipt verifier with collection-only, empty, skipped, duplicate, unexpected and failed reports and a same-set wrong-head receipt. Exercise mismatch before execution as well.
- `tree_guard_zero_suite_needs_pytest_result` drives compiled selection and gate with an affected code PR with no selected suites and missing or false pytest output. It also drives a full queue event. Missing or skipped general pytest fails both guarded routes even with all other jobs passing. Exercise the text-only control.
- `tree_guard_keeps_full_and_affected_invocations_distinct` uses installed pytest and the real affected wrapper in a synthetic checkout with a guard and sibling. Assert one observed guard, sibling preservation, guard-only pass and full queue staying full. Keep the existing workflow argv and Postgres controls.

## Non-goals

CI tier changes, writing Python, changes to writer receipts and relaxation of full queue coverage are outside scope.

## Acceptance

Run all three card targets. Obtain the sanitized affected incident fixture from the CI evidence owner when available and record any missing original run linkage. Obtain the current scoped Gate-Edit before rollout. Preserve the original review's independent-set, exact-head, gate and sibling execution requirements in the live receipt evidence.
