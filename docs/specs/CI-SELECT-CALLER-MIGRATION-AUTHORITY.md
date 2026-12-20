# CI-SELECT-CALLER-MIGRATION-AUTHORITY

- plan_source. Supplied keeper digest for `plangraph:CI-SELECT-CALLER-MIGRATION-AUTHORITY`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `0cdd22376502ba7c9ab603a060bd273c2ad704b6ea3405efa44405eec68dbcfc`.
- tree SHA-256. `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy. Retain the operator decision or verified existing decision, the affected commit and parent, and the pinned language-gate result in the keeper item.

## Objective

Bind the already landed selector migration's actual caller edits and Rust test replacements to verifiable operator authority.

## Decision sources

Commit `0d7da35e6` removed `tools/ci_select.py`, converted callers and records `Python-Edit: D-7222 CI selection moved to Rust` and `Test-Removal: D-7207`. Its immediate parent `c41bc8717` already contains D-7222 in `tools/new_code_decisions_index.txt:12`, as does the pinned main. `rust/pg-policy/src/line_policy.rs::python_authorized` reads trusted operator decisions and `rust/pg-policy/src/python_ports.rs` validates port declarations and surviving references. Verify the authorized decision's path and test scope and use the actual comparison base for each gate receipt.

## State and ownership

The operator or delegated decision owner owns the authorization. The implementer owns the evidence linking the decision to the reviewed delta. Enumerate every Python path and old symbol from the migration commit's changed paths. Map production callers to the Rust command or retired path, and removed tests to named Rust equivalents or an explicit removal decision. Retain the receipt and decision locator in the keeper record.

## Call paths

Replay the native CI selector and the base-pinned language decision over the exact migration comparison. Distinguish authority available on that historical comparison base from authority now present on main. If the original decision is too broad or absent on the required comparison base, obtain a decision naming exact paths and operations and have it land through the existing authority path before any future caller edit. Existing Python is governed by D-7207. New caller work moves to Rust with at most the one allowed literal bridge line and deletions.

## Reuse

Use `pg-policy check-new-code-lang` and the existing Rust CI selector and tests. Any separately needed authority publication follows the existing operator decision index workflow.

## Tests

Verify that the deleted module has no active import, retained Python references are historical fixtures if any, and the migration's Rust selection and gate fixtures reach the normal CLI. Check that a decision absent from its comparison base cannot authorize a historical edit by appearing only in its proposed head.

## Non-goals

A new code port, rewriting history or a permission exception for unrelated Python paths.

## Acceptance

Run the card check and record the full commit, full comparison base, exact affected caller and test inventory, decision ID and gate verdict. Record an unresolved authority gap if the historical check cannot be established.
