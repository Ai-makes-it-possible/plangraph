# CAP-DROP-MERGE-BATCH-MAX-LINES

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 095ab0a8b5270637b7f0ef40bdcb1956d463e22944faa908af82fa9713530a61
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 022879adc4cea43402f38ec313bff3cef36f83347c6b0de80afe6587d380b15a
- tree SHA-256. 65875dcaf4abfb7de9187198b25505cfb51a188574504eddf7e99962ac9eeca0
- evidence_after_deploy. Attach planner output and disposable build evidence. No live landing or workflow changes are required for acceptance.

## Objective

Remove aggregate changed-line limits from batch planning and build admission while preserving PR-count grouping and HIGH separation.

## Decision sources

D-6114 removes changed-line caps and retains rule 3.18's 6000-line batch trigger. `tools/merge_batch.py:224` still defines the removed flag. `tools/merge_batch_plan.py::plan_batches` combines PR count and line totals. `tools/merge_batch_build.py:263` runs that same plan before building. The landed MERGE-BATCH-SPLIT-AND-SIZE recovery runbook covers red trains, not this planner. Keep its first-parent and dependency recovery instructions. D-7207 supersedes any direct Python edit plan.

## State and ownership

Keep PR snapshot, base, readiness, file tiers and stack parent data as the grouping inputs. Retain changed-line totals as display data if consumers need them. Remove their role in split, refusal and forced-build evidence. Preserve atomic stacks, exclusions and HIGH separation. An oversized indivisible stack may still produce the existing PR-count refusal. Planner remains read-only. Build retains normal merge/recovery ownership.

## Call paths

Use the same native grouping result for plan and build refusal. Remove `--max-lines` and its line-based refusal fields from the production parser after the Q1 parity cutover puts native plan and build admission on main. This card is blocked until the committed base contains that native owner and the production command dispatch, and the prerequisite proves both entry paths call the same implementation. The proposed post-cutover scope assumes that the prerequisite has created `rust/plangraph-cli/src/merge_batch_plan.rs`, its `cli.rs` module and their production dispatch. The card probes both source files and the committed dispatch before testing. Rebase the predicted paths, change budgets and probes to the landed owner before dispatch. The prerequisite owns module creation, registration and docs-map mappings for the port. Preserve `--max-prs`, force-set and diagnostics for its other refusal paths, output ordering, and rule 3.18's distinct batching threshold.

- E1. Merge-batch plan.
- E2. Merge-batch build admission.
- E3. Stack and tier controls.

## Reuse

Use the native equivalents of `tools/merge_batch_plan.py::stack_sorted`, `tools/merge_batch_plan.py::exclusions` and `tools/merge_batch_plan.py::high_patterns` established by the parity cutover. `rust/plangraph-cli/src/batch_size.rs::plan` sizes writer packages and is outside merge grouping. Avoid pulling review and replay execution into the planner.

## Tests

- X1. E1, changed. cargo target merge_batch_line_ceiling::plan_ignores_aggregate_line_totals. Asserts B1's observable result. File rust/plangraph-cli/tests/merge_batch_line_ceiling.rs — new.
- X2. E2, changed. cargo target merge_batch_line_ceiling::build_admits_large_standard_batch. Asserts B2's observable result. File rust/plangraph-cli/tests/merge_batch_line_ceiling.rs — new.
- X3. E3, changed. cargo target merge_batch_line_ceiling::plan_retains_count_tier_and_stack_rules. Asserts B3's observable result. File rust/plangraph-cli/tests/merge_batch_line_ceiling.rs — new.


## Non-goals

Leave writer sizing, workflow checks, landing receipts, stack conflict handling and existing rule 3.18 trigger policy in their owners.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Run production plan on three standard PRs totaling 5000 changed lines. Expect one batch, no line refusal and no accepted `--max-lines` option. | X1 |
| B2 | E2 | Invoke production build admission on the same three-stack fixture without force. Verify it reaches merge preparation, then pair with a real PR-count or HIGH refusal before merge preparation. | X2 |
| B3 | E3 | Exercise a large indivisible stack, base mismatch, missing eligibility, mixed tiers and deterministic grouping through plan and build validation. | X3 |

Run X1 through X3 against the production plan and build entries after the parity cutover. B2 must reach the real build preparation without force-set in the 5000-line fixture. Public CLI and CI docs change with the effective removal in the same policy PR. Keep documentation edits blocked while the production Python planner or build still applies the line limit.

Run the card check. Test rows X1, X2, X3 appear in the card command and tree.

At rebase, verify that the edited native files are covered by the port’s landed docs-map rules. Include the affected planning and build documentation in the same policy change.

## Questions

- Q1. Which production caller migration should own the cutover? Default: port plan and its build-admission consumer as a prerequisite, then rebase this narrow policy card and update exact native paths. Option B: authorize a separately scoped compatibility cutover preserving the old launcher while it invokes the native planner. Both options require a landed and verified shared native entry before the cap and documentation changes.
