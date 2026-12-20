# CI-DISPATCH-ON-MAIN-COMPUTES-BASE

- plan_source. B2 work brief and repository evidence for `plangraph:CI-DISPATCH-ON-MAIN-COMPUTES-BASE`.
- base commit. `08bbad8e9dde3b62bd513b1275136e465722ac7e`.
- card SHA-256. `0b57bfcc270f06054edb5bb428b3db7c88f6802f439090d7217a9f89d00eacd5`.
- tree SHA-256. `23edf22f83ed3549a01483b72dcfed1c960cf9a876db5b1327876b2319546d2e`.
- evidence_after_deploy. Retain the first hosted or installed-hook result that exercises the corrected path.

## Objective

Dispatch Tests on main using the requested head's first parent as the affected comparison base (`.github/workflows/tests.yml:119`, `rust/plangraph-cli/src/ci_select/command.rs::select`).

## Decision sources

Use the event name, the selected head ref and the event head SHA supplied to Rust. For a main dispatch without a supplied base, resolve the head's first parent in Git. If it cannot be resolved, refuse selection before the required gate runs. A force-full request and the choice of comparison base are independent (`rust/plangraph-cli/src/ci_select/command.rs::selection_mode`).

## State and ownership

Rust publishes the resolved `base` output to the existing selector output channel after successful selection. The workflow uses that value for affected jobs and avoids invoking the required gate for a main dispatch whose selector produced no base (`.github/workflows/tests.yml:55`, `:554`, `:1186`, `:1750`). The failed select job retains the refusal diagnostic.

## Call paths

Pass the event head and ref through `ci select` and consume the existing `base` output. The comparison stays tied to the event SHA if main advances. Adding a required gate admission condition depends on operator confirmation of D-7338 scope.

## Reuse

Use the shared Rust Git command and the selector's existing diff and output path (`rust/plangraph-cli/src/ci_select/command.rs::select`).

## Tests

`main_dispatch_uses_the_event_heads_first_parent` replays the live selector step on a merge commit where main has advanced and both parents are distinguishable. The base selector emits an empty base and selects unrelated suites. `main_dispatch_refuses_a_head_without_a_first_parent` checks the root-commit refusal, absence of a published base, and the required gate's admission expression. The base selector succeeds on that root.

## Non-goals

Keep non-main dispatch, explicit --base and merge queue tier selection intact (`rust/plangraph-cli/src/ci_select/gate.rs::full_required`, `.github/workflows/tests.yml:174`).

## Acceptance

`cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test ci_workflow_rules main_dispatch` exits zero and runs the named regression.
