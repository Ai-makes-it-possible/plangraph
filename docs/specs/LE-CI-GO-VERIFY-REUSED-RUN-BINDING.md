# LE-CI-GO-VERIFY-REUSED-RUN-BINDING

- plan_source. Supplied item plangraph:LE-CI-GO-VERIFY-REUSED-RUN-BINDING, priority 8, review tier high. SHA-256 74c934a32b38480426713286d1ae8e148a0947f4016a017b55254b432e617b58 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. e69eada39a62406a13dd4d577e81e413460efa6e080369b3b20aed7f2f899fb8
- tree SHA-256. 6e2b7a7fda01160c37e8d46d943f17bc630ad2e7d0b162b66659f7e96dc48fa9
- evidence_after_deploy. Archive the offline receipt and negative controls. The GO cutover has separate evidence and authorization.

## Objective

CI can prove and report a full-run binding for a tree-identical reword before GO accepts it.

## Decision sources

The supplied incident names a Python selector no longer on this base. `ci_select/dispatch.rs::verify` and `reusable` now require the run head to equal the candidate head. `go_collect.rs::collect` and `go_verify.rs::ci` also require equality. First make the proof available under the active Rust policy.

## State and ownership

Accept an explicit immutable source head and destination head. Resolve both Git commits locally, require exactly equal trees and the same protected comparison base, and require pinned producer identity, repository, workflow blob, latest green attempt, and every mandatory full-tier job on the source at that attempt. Bind both heads, tree, base, workflow identity and run plus attempt in the returned receipt. A missing coordinate, read failure, wrong tree or suite gap produces no receipt.

## Call paths

Expose read-only proof output under `ci_select/command.rs::reuse_full` with an explicit `--source-head SHA` in read-only proof mode. Keep the normal `--head SHA` as the destination and emit one JSON receipt with no suite-selection output in this mode. Extract proof argument handling from the already oversized command module into dispatch.rs. Exercise `dispatch.rs::verify` and `verify_jobs` through the existing fixture with both identities. An operator-class rollout requires the ordinary Gate-Edit authority for any guarded file.

- E1. Rust full-dispatch proof against the forge fixture and local Git objects.

## Reuse

Reuse `dispatch.rs::scope`, `receipt`, `latest` and `verify_jobs`. Do not treat the ordinary CI status description in `land/ci_full.rs::attempts` as a two-head binding.

## Tests

- X1. E1, changed. cargo target plangraph_cli::ci_select::dispatch::tests::ci_select_dispatch_proof_binds_to_the_exact_green_attempt. Asserts B1's observable result. A legitimate tree-equal reword yields the exact two-head bound receipt for the full attempt. A tree change, non-full run, or substituted workflow or attempt yields refusal.

## Non-goals

Proposed follow-up CI-GO-CONSUMES-REWORD-REUSE-RECEIPT owns protected publication and retrieval and wiring through GO collection, verification, row publication and replay. This slice provides its prerequisite proof with exact-head gating still in force.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A legitimate tree-equal reword yields the exact two-head bound receipt for the full attempt. A tree change, non-full run, or substituted workflow or attempt yields refusal. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
