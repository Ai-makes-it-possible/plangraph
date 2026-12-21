# LE-AFFECTED-TESTS-MISS-RUST-TESTS-OF-PYTHON-TOOLS

Verify Rust test selection for changes to retained Python tools

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 74aac71028b16e7b58784bf3ec0904772e3642e8f7a371ac015a85100915fd5c.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 3ec74f89e21add7a01251720218c8cf7b1485bdead5fb1831fcd8e3b2731907a
- tree SHA-256. a20a416281db132912d261d9e8f60b64df061330853f3cf04ef85c78c4e44827
- spec format. typed-facts
- evidence_after_deploy. Record the affected-run plan and selected target results for a change limited to the incident's Python utility.

## Objective

Select and run Rust consumers of changed Python tools and detect unregistered dynamic Python invocations.

## Decision sources

`rust/plangraph-cli/src/fast_check_affected.rs::references` already calls the committed path/stem scan at `tools/preflight.py::brief_test_files`. It finds the import in `rust/plangraph-cli/tests/landing_report.rs`. The remaining gap is durable exact selection coverage and dependencies a literal scan cannot see. `rust/plangraph-cli/src/fast_check_selector.rs::plan` only scans after the Rust/Python suite condition and outside train mode. CI-SELECT-PORTED-TO-RUST shipped the Cargo runner. Preserve that path and remove its dependence on a suite hint for changed tool inputs.

## State and ownership

Derive literal dependencies from tracked Rust tests and their support files on a fresh checkout. Record only explicit dynamic dependencies the static scan cannot resolve, keyed by tracked Python path and owning Rust test source. Resolve support to its registered target via the current target resolver. Treat invalid dynamic rows, unresolved declared consumers and scan errors as named selection failures. Use both names of renames/deletions if the diff provides them.

Generate one canonical docs-map fragment per source for `rust/plangraph-cli/src/fast_check_python_inputs.tsv`. Each maps to `docs/TESTING.md`. The card glob authorizes the generated map filenames.

## Call paths

E1. Drive local fast-check planning and `rust/plangraph-cli/src/fast_check_selector.rs::print_rust_test_plan` for the same changed path set. Shared scan logic belongs in the plangraph-cli crate. E2. Run the committed coverage check on source-level Python invocations in Rust, exercising recognized literal paths, inline imports and an unaccounted dynamic launcher.

- E1. Affected Rust plan from tool-only changes.
- E2. Tracked invocation inventory.

## Reuse

Keep `rust/plangraph-cli/src/fast_check_affected.rs::targets` as the Cargo target resolver and preserve the current scan's literal semantics. Keep other callers of the retained Python brief scan under its current contract. Update the Rust selector rather than adding logic to `tools/affected_tests.py`.

## Tests

- X1. E1, changed. cargo target fast_checks::paths::python_tool_change_selects_its_rust_landing_consumer. Asserts B1's result. File `rust/plangraph-cli/tests/fast_checks/paths.rs` (changed). Test new. Drive the production local fast-check plan with only tools/merge_batch_util.py changed and selector hints for both Rust and Python false. The base skips reference discovery in this case. Require landing_report in the Cargo argv and exercise its target. Use the hosted Rust test plan as a parity control because it already scans independently of those hints.
- X2. E2, changed. cargo target plangraph_cli::fast_checks::selector::affected_rust::tests::python_launch_inventory_rejects_unaccounted_dynamic_paths. Asserts B2's result. File `rust/plangraph-cli/src/fast_check_affected.rs` (changed). Test new. Add a tracked fixture Rust consumer with a dynamic invocation and require the diagnostic until its exact input is registered. Verify a tracked path or explicit import resolves without an override.

## Non-goals

Python test selection changes and the generic brief-tests CLI port are outside this item.

## Acceptance

Run the named Rust checks and inspect the production affected plan for a Python-only change to tools/merge_batch_util.py. Force both local suite hints false and verify the Rust target list still contains landing_report with a positive execution count. The hosted plan is a control.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A Python-tool-only local change keeps its Rust consumer selected even when both hints are false. | X1 |
| B2 | E2 | A dynamic invocation without its tracked input fails the committed inventory check. | X2 |
