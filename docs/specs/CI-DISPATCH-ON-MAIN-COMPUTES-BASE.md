# CI-DISPATCH-ON-MAIN-COMPUTES-BASE

- plan_source. B2 work brief and repository evidence for `plangraph:CI-DISPATCH-ON-MAIN-COMPUTES-BASE`.
- base commit. `08bbad8e9dde3b62bd513b1275136e465722ac7e`.
- card SHA-256. `80f828c271696fa4ac505c88e19752c0f964cef897aeb068f9baf3f6c737e5e8`.
- tree SHA-256. `50b2c8679da7258f0352d0d7a49f63f83f48e84cb2a4201fc811f4a0fbe671ca`.
- evidence_after_deploy. Retain the first hosted or installed-hook result that exercises the corrected path.
- status. PARTIAL under D-7341 (c). The existing `jobs.ci-gate.if` still runs the gate after a selector refusal.

## Objective

Dispatch Tests on main using the requested head's first parent as the affected comparison base (`.github/workflows/tests.yml:119`, `rust/plangraph-cli/src/ci_select/command.rs::select`).

## Decision sources

Use the event name, the selected head ref and the event head SHA supplied to Rust. For a main dispatch without a supplied base, resolve the head's first parent in Git. If it cannot be resolved, the selector records the empty base and refuses. A force-full request and the choice of comparison base are independent (`rust/plangraph-cli/src/ci_select/command.rs::selection_mode`).

## State and ownership

Rust publishes the resolved or explicitly supplied `base` to the selector output channel. An explicit empty base produces `base=`, even when selection refuses or writes JSON. A successful plain-text selection writes the same ordered record to stdout and the Actions output file (`rust/plangraph-cli/src/ci_select/command.rs::select`). Affected jobs read the base output. The gate job still runs after a missing-parent refusal (`.github/workflows/tests.yml:55`, `:554`, `:1186`, `:1754`).

## Call paths

Pass the event head and ref through `ci select` and consume the existing `base` output. The comparison stays tied to the event SHA if main advances. D-7341 (c) preserves the current gate job condition.

## Reuse

Use the shared Rust Git command and the selector's existing diff and output path (`rust/plangraph-cli/src/ci_select/command.rs::select`).

## Tests

`main_dispatch_uses_the_event_heads_first_parent` invokes the selector on a merge commit after main advances. `main_dispatch_refuses_a_head_without_a_first_parent` requires a refusal and an empty base output for a root commit. `selector_publishes_the_explicit_base_across_output_paths` covers full and affected selection, the JSON early return, and invalid selection metadata at the CLI.

## Non-goals

Keep non-main dispatch, explicit --base and merge queue tier selection intact (`rust/plangraph-cli/src/ci_select/gate.rs::full_required`, `.github/workflows/tests.yml:174`).

## Acceptance

`cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test ci_workflow_rules` passes the three named selector regressions. Gate admission on missing-parent dispatches remains open.
