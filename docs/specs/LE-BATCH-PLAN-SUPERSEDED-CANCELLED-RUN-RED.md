# LE-BATCH-PLAN-SUPERSEDED-CANCELLED-RUN-RED

Use the latest same-check attempt when evaluating batch CI

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 22b537c28a8ae7fc4a672edfb9e59aa919ea6031fccc834d83630e1216af80a5.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 73e1a18c2132a6efad41e3cb336c41beadabeb5c5e648d03681aa3d5f83c4156
- tree SHA-256. db58cb9bca3deb38118406e5b86e51ebd08aaa28800e728b623f46977f0edd82
- spec format. typed-facts
- evidence_after_deploy. Record a replay of the two incident orderings plus the pending/ambiguous cases with normalized PR head and winning check identities.

## Objective

Keep an old cancelled check from excluding a green head and retain a cancellation on the newest attempt as a refusal.

## Decision sources

D-6298 and D-6336 govern the supplied batch-plan incident. `tools/merge_batch_util.py::ci_state` loops over all rows, with failure ahead of pending and a historical metadata exception. `tools/merge_batch_util.py::norm_pr` consumes that result and `tools/merge_batch.py::cmd_plan` is its historical entry point. Under D-7267 normal landing now uses independent PRs and the GitHub queue. Whether any authorized batch-plan compatibility path remains is an open question.

## State and ownership

Activation requires a recorded decision naming an authorized surviving caller and the exact compatibility entry point. Keep the current card non-dispatchable until that decision and a replacement card with the complete caller set are recorded. Follow the existing decision-before-activation pattern in `docs/specs/DUP-GATES.md`.

If compatibility is retained, the replacement card owns one migration. Route every live caller through the Rust owner and remove the replaced Python normalization in the same landing. The replacement card must first confirm how the call sites can be migrated under D-7207. If compatibility is retired, record the disposition on the item and close the implementation lane. The sole documentary scope is `docs/landing-train.md` for the approved compatibility or retirement note, under owner authority. The owner records operational evidence on the Keeper item. The current card denies automated writes and deliberately fails its implementation check. Before publishing this card to the feeder's checkout, the router must flag the item for operator handling and verify its absence in the agent-ready inventory. The feeder requests that inventory in `rust/plangraph-cli/src/feeder/form.rs::ready_for_project`, and `src/plangraph/views.py::ready` applies the operator exclusion.

## Call paths

At the base, `tools/merge_batch.py::cmd_plan` uses the retained PR normalization in `tools/merge_batch_util.py::norm_pr`. `tools/merge_batch_build.py` also consumes the historical plan contract. Confirm actual active callers before assigning ownership.

- E1. Operator disposition of the historical plan entry point.

## Reuse

Choose the same run chronology and metadata filtering as the native observer in `rust/plangraph-cli/src/wait_ci_rollup.rs::rest_verdict` for the `tests` workflow. That function reports a workflow-wide outcome and cannot reduce arbitrary per-check rollups. Keep the producer-scoped normalization in the shared Rust planning path and preserve the historical contract as read-only.

## Tests

Reserve regression cases for the activated replacement card. Older cancellation followed by green stays green. Newest cancellation stays red. Newer pending and ambiguous chronology stay non-green. Retain producer and exact-head isolation and metadata-only filtering.

## Non-goals

A parallel Rust CI-state authority is outside the migration contract.

## Acceptance

The planning owner records the surviving caller and approves a single-owner migration with an exact Rust test target, or records retirement. Until then agent-ready exclusion controls dispatch and the card check refuses automated completion. The historical requirement remains open.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The operator records a single-owner migration or retires the historical path. | judged E1: open ownership decision / require named caller and replacement card or recorded retirement / operator decision on the item |

## Questions

- Does an authorized caller still need merge_batch plan? Option A (default) would confirm the surviving caller, then approve the Rust replacement before dispatch. Option B would retire this item with batch-plan compatibility if current landing no longer uses it.
- For legacy checks with incomplete timestamps, which stable run metadata is available? Option A (default) would require ordered suite/run attempt data or fail non-green. Option B would accept a documented provider-supplied ordering if verified on the actual rollup.
