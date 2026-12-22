# Require case-level parity for deleted Python tests

plan_source: sb31-1107 item plangraph:PORT-DELETED-TESTS-NEED-A-PARITY-TABLE from attended-impl-1107 on pipeline-plan-1106 orders, D-7207
base commit: d328aed20
card SHA-256: 6fa451625bbde2bd6ee1120b0f0e2647befb5eac36c3e70d7905a651c6205738
tree SHA-256: b7406a1616de4d2c0f3b0563ff9c3f5d0c6acc768938ac1ac926e10b05ee5ff2
evidence_after_deploy: Save the required CI refusal for a missing case, the green rerun with the complete table, and the published case inventories for PRs #1606 and #1604.

## Objective

Make the existing Rust port gate refuse a deleted Python test case unless its change identifies a Rust assertion of equivalent behavior or explains why that case is unreachable. An unresolved case inventory requires a Rust target for the whole test.

## Decision sources

- D-7207 freezes Python. The current test-removal gate finds removed names and requires a `Test-Removal: D-<digits>` trailer. Read its ordinary and merge rules in `tools/ci_commit_gate.py::_commit_removes_test`, `tools/ci_commit_gate.py::_merge_removes_test` and `tools/ci_commit_gate.py::check`. Extend that policy with case-level evidence in the existing native port validator at `rust/pg-policy/src/python_ports.rs::check`. The base-pinned Python gate keeps enforcing the existing trailer, including for non-Python tests. Rust owns parity enforcement through the current native gate entry point.
- [MERGE-GATE-OFFLINE-RUST-PORT](MERGE-GATE-OFFLINE-RUST-PORT.md#tests) requires preservation of its Python test cases. That spec owns the offline decision and its assertions. The new gate makes case-level evidence mandatory for later ports. [LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED](LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED.md#objective) owns the separate train advisory for lane-only test loss. Use the existing trailer check's parent and replay attribution for resolutions in a gated range.
- The supplied audit reports 60 deleted functions and 308 collected cases in PR #1606, including 72 weaker and 24 dropped cases, 22 of which covered fail-closed refusals. PR #1604 removed lines from `tests/test_keeper_messages.py` under the existing trailer. Treat the counts as audit inputs. Reconstruct the actual revisions and case identities before recording evidence, including a zero count if a diff removes assertions but leaves all functions and collected cases present.

## State and ownership

The committed Git range owns the source, attribution and table. For each ordinary deletion compare the parent and commit, checking base membership and final absence as the existing trailer gate does. For a merge use the resolved tree against the automatic replay tree and use both parents for conflicted paths. Preserve the landing-base restriction for inherited main syncs. An inherited clean deletion belongs to the original deleting commit. Attribute a resolution-only deletion to the merge. Deduplicate the same removed identity across parents. Use common-base case indexes when available and a parent-qualified index for parent-only cases. Follow detected renames with unchanged collected identity and exclude retained or restored cases. A reduction in collected rows for a retained function is a case deletion, including a reduction caused by a changed parameter or fixture source. Compare collection inputs from committed module bindings, imported aliases, ancestor hooks and transitive fixture dependencies. Use the last unconditional definition for duplicate Python names. Conditional definitions and sources that cannot be enumerated are opaque. When the opaque collection changes or disappears, require one row with `UNREADABLE` in `python_case` and a real Rust target. Include the file and revision for unreadable Git objects.

Store each change's table at `docs/test-parity/<ITEM-KEY>.tsv`. Use one direct-child UTF-8 file with LF lines and the following header with one literal tab at each `<TAB>`.

```text
python_path<TAB>python_test<TAB>python_case<TAB>rust_path<TAB>rust_test<TAB>rust_case<TAB>decision<TAB>reason
```

Each row has eight unquoted fields, with no escaped tabs. The first three fields form a unique key. Use repository-relative paths, Python class-qualified test names where applicable, and `-` for a nonparametrized Python case. For supported static parametrization use zero-based indexes of each decorator's original row order, in source top-to-bottom decorator order, joined with dots. Include the value or explicit pytest ID in audit prose when it explains a mapped case. For a retained function, match cases by the parsed argument binding and values, explicit ID when present, and occurrence order for duplicates before assigning removed cases their original indexes. Reordering existing cases preserves those cases. For a conflicted resolution use `p1:` or `p2:` before the parent-local case index when the binding did not exist in the common base.

For a replacement, `rust_path` names the committed `.rs` source, `rust_test` names its actual test function with any inline module qualification, and `rust_case` identifies a unique `// parity-case: <label>` immediately beside the asserting row or statement inside that function. Require `decision` and `reason` to describe the outcome and grounds that the Rust case asserts. Resolve a real test attribute and a unique function and marker using syntax and source spans. Check the target at the range tip. Reject ignored or conditional Rust targets whose execution is not statically established, including enclosing modules. A syntactically valid reference is a mechanical check. The reviewer compares the old and new assertions, including refusal codes, precedence and absence of side effects when they were part of the old case. For an unreachable case use `UNREACHABLE` in `rust_path`, `-` in `rust_test` and `rust_case`, and state the former decision and concrete invariant that makes the input unreachable in the last two fields. Blank fields, duplicates, unknown identities and nonexistent Rust targets refuse.

Add evidence in any commit of the range. Newly added or changed rows and their Rust targets must exist at the exact head. This allows open branches to append evidence for older deletions. A prior identical row or historical inventory cannot satisfy a new deletion. Read the final range's changed tables once. The gate reads regular Git files and never executes candidate collection hooks. Diagnostics name the deleting revision, path, test and case.

## Call paths

- Run this extension through `rust/pg-policy/src/lib.rs::check` and `rust/pg-policy/src/python_ports.rs::check`. Discover protected Python test removals from Git before the existing port-trailer filter so partial-file deletions and trailerless changes also reach the validator. Keep the existing file-level retirement and language checks. CI already calls `tools/check_new_code_lang.py::main` via `.github/workflows/tests.yml:279` and gates on that job. The native writer path already calls `rust/pg-policy/src/lib.rs::check_writer_commit` from `rust/pg-hook/src/writer_commit.rs:211`. Both reach the same validation. Delimit activation using the presence of the new native test-removal module at the protected range base, so old ranges remain replayable. Exercise the active and pre-activation paths in fixtures.
- Expose the validator through pg-policy for real Git merge histories in `rust/pg-policy/tests/python_ports/parity_merges.rs`. Keep the older trailer assertions in `rust/pg-spawnd/tests/ci_resolution_test_removal.rs`. Spawnd has no pg-policy dependency from these tests, so its Windows cross check does not require the Python grammar's C compiler.
- Treat changes to the validator and its activation as Gate-Edit work requiring the operator decision and protected review. The existing literal path list at `tools/ci_commit_gate.py:99` does not name the native port validator. See Q2 for enforcement of the gate edit's own authorization without editing those Python paths or the workflow.

## Reuse

Use `rust/pg-policy/src/python_ports.rs::test_file` with the existing gate's protected test-path rules at `tools/ci_commit_gate.py:63` as a coverage floor. Use the crate's existing tree-sitter Python grammar as in `rust/pg-policy/src/python_ports/references.rs:253`, and its existing `syn` full syntax support from `rust/pg-policy/Cargo.toml:11` for Rust test references. Reuse `rust/worker-core/src/git.rs::git_bytes` for NUL-delimited paths with an explicit repository root. Keep execution in the native port check and exercise the existing Rust range-gate and merge-resolution fixtures. Resolve the test docs mapping with `rust/worker-core/src/writer_docs_map.rs:5` and remove that test's entry from the frozen unmapped inventory when its mapping lands.

## Tests

| ID | Rust test | File | Status | Assertion |
| --- | --- | --- | --- | --- |
| E1 | `python_test_removal_accepts_complete_parity_table` | `rust/pg-policy/tests/python_ports.rs` | new | Run the CI range gate with deleted plain and parametrized cases, valid named Rust assertions and a justified unreachable row. On an active base it passes with all rows and refuses when the table is removed. On a base before activation the old verdict still passes with the valid trailer. |
| B1 | `python_test_removal_refuses_missing_parity_row` | `rust/pg-policy/tests/python_ports.rs` | new | Delete one function from a retained file with a valid Test-Removal trailer and no row. Refuse and name the file and qualified function. Accept a valid later-commit row and refuse evidence purged before the head. |
| B2 | `python_test_removal_requires_every_parametrized_case` | `rust/pg-policy/tests/python_ports.rs` | new | Delete a parametrized function with stacked decorators and one absent combination. Remove a row from a retained function, preserving another by reorder. Refuse the exact missing case in each removal and exercise the UNREADABLE refusal and acceptance with a real Rust target. |
| B3 | `python_test_removal_refuses_bad_table_targets_at_head` | `rust/pg-policy/tests/python_ports/parity.rs` | new | Reject a nonexistent file or function, same-named helper, marker outside the named test, duplicate and stale rows. Cover ignored and cfg-disabled tests, a neighboring literal row marker, and a target removed at the final tip. |
| B4 | `python_test_removal_refuses_unreachable_without_reason` | `rust/pg-policy/tests/python_ports.rs` | new | Refuse an UNREACHABLE row with empty or whitespace-only justification and name the Python case. |
| X1 | `resolution_requires_parity_for_the_tests_it_drops` and related cases | `rust/pg-policy/tests/python_ports/parity_merges.rs` | new | Through the native range validator exercise clean inherited deletion, resolution-only deletion from either parent and inherited sync dropping a landing-base test. Name the owning commit and case on refusal, and accept an exact resolution table. |

## Non-goals

The native parity gate verifies coverage references and leaves semantic equality to review. Python source and tests, workflow wiring, the offline merge-decision implementation, and the existing non-Python test-removal policy are outside this implementation.

## Acceptance

Run both Rust targets in the card. The pg-policy target owns native parity and the spawnd target preserves the independent trailer rules. The five refusal classes and the complete table must be exercised through production range validation. Land with the Gate-Edit disposition and verify that the required CI job rejects the missing-case fixture and passes the complete-table fixture.

Record #1606 and #1604 in `docs/test-parity/history/pr-1606.tsv` and `docs/test-parity/history/pr-1604.tsv`. Use the same columns and bind each archive to its verified base and head in `docs/ci-gate.md`. The historical files may use `GAP` in `rust_path` with the observed weaker or missing assertion stated in `reason`; this value is invalid in a live table. Audit #1606 against the cited case-count findings, and inventory every affected function or parametrized case for #1604. If #1604 removed assertion lines with no removed case, keep the header-only inventory and document the affected function and assertion change in the audit note. Record any difference from the item digest with its diff evidence. The gate never reads the historical directory.

## Open questions

- Q1. The ci3-1115 owner disposition uses literal Python list and tuple data, named static sources, explicit IDs and stacked decorators when they can be resolved from Git. Escaped, prefixed and adjacent string literals are static where the grammar supports their decoding. Missing or dynamic source bindings, ID callbacks and parametrized fixture dependencies that cannot be enumerated require one UNREADABLE row with a Rust target. UNREACHABLE applies only to a known case.
- Q2. Which protection activates the Rust rule? **A (default)** use the already required native port check and require a recorded Gate-Edit disposition before landing this card. **B** wait for a separately authorized protected commit-gate cutover and wire this same validator through its native entry point. Either option uses one parity implementation and leaves the frozen Python gate untouched.
