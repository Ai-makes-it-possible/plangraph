# CI-SELECT-CALLER-MIGRATION-AUTHORITY

- plan_source. Supplied keeper digest for `plangraph:CI-SELECT-CALLER-MIGRATION-AUTHORITY`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `9ace82a836eec8657174ae6768b46f6b81b46b7ae38603a4153c562e00a90c91`.
- tree SHA-256. `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy. Retain the operator decision or verified existing decision, the affected commit and parent, and the pinned language-gate result in the keeper item.

## Objective

Bind the already landed selector migration's actual caller edits and Rust test replacements to verifiable operator authority.

## Decision sources

Commit `0d7da35e6` removed `tools/ci_select.py`, converted callers and records `Python-Edit: D-7222 CI selection moved to Rust` and `Test-Removal: D-7207`. The sole `comparison_base` is its immediate parent `c41bc8717`. That tree already contains D-7222 in `tools/new_code_decisions_index.txt:12`. `rust/pg-policy/src/line_policy.rs::python_authorized` reads trusted operator decisions and `rust/pg-policy/src/python_ports.rs` validates port declarations and surviving references. Verify the authorized decision's path and test scope against this comparison.

## State and ownership

The operator or delegated decision owner owns the authorization. The implementer owns the evidence linking the decision to the reviewed delta. Enumerate every Python path and old symbol from the migration commit's changed paths. Map production callers to the Rust command or retired path, and removed tests to named Rust equivalents or an explicit removal decision. Retain the receipt and decision locator in the keeper record.

## Call paths

Replay the native CI selector and the base-pinned language decision over the exact migration comparison. Distinguish authority available on that historical comparison base from authority now present on main. If the original decision is too broad or absent on the required comparison base, obtain a decision naming exact paths and operations and have it land through the existing authority path before any future caller edit. Existing Python is governed by D-7207. New caller work moves to Rust with at most the one allowed literal bridge line and deletions.

## Reuse

Use the native `check-new-code-lang` gate and the existing Rust CI selector and tests. The binary entry point in `rust/pg-policy/src/main.rs::main` accepts `--base` and `--head` directly, so the card invokes `pg-policy` with those two flags. Any separately needed authority publication follows the existing operator decision index workflow.

## Tests

Verify that the deleted module has no active import, retained Python references are historical fixtures if any, and the migration's Rust selection and gate fixtures reach the normal CLI. Check that a decision absent from its comparison base cannot authorize a historical edit by appearing only in its proposed head.

## Non-goals

A new code port, rewriting history or a permission exception for unrelated Python paths.

## Acceptance

Run the card check. It resolves the full migration commit and parent through Git, verifies the evidence pins both exactly, and recomputes the native language gate over that range. Record the command result, exact affected caller and test inventory and decision ID. If the historical gate refuses, retain the diagnostics and record an unresolved authority gap.
