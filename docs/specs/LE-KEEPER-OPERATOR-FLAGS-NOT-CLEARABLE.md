# LE-KEEPER-OPERATOR-FLAGS-NOT-CLEARABLE

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-OPERATOR-FLAGS-NOT-CLEARABLE` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. f80a32e103b8a9747dae7378b77515d1eb3fd6b421a68a0944658aa3bbbdb714
- tree SHA-256. 02996bdff07ec29b265f8743b72ce9220b407c3ddbda8d5143be8aff576449bd
- evidence_after_deploy. After authorization, read back operator and waits_on_operator for the item named in the D-6753 lift and record the single attributed event.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Let the router lift an operator gate through one audited keeper batch operation backed by an operator answer.

## Decision sources

`src/plangraph/keeper/store_ops.py::{_check_op_shape,_run_op,_execute_ops}` governs batch shape, roles, and settlement. `src/plangraph/keeper/store_answer.py::_check_answer_decision` is the existing answer-check seam. Use the protected row's BY field for operator authority as in `src/plangraph/keeper/store_runs.py::_operator_authority`, and require a verified structured answer binding to the item. An arbitrary decision row or shape-valid D-id is insufficient. `src/plangraph/keeper/store_read.py:201` and `src/plangraph/keeper/snapshot_filter.py:149` derive `waits_on_operator` from stored `operator` and lifecycle state.

## State and ownership

Under the existing apply_ops transaction, change stored `operator` to false and emit one state event carrying canonical D-id and authenticated actor. Derived reads clear automatically. Wire replay for the same result. Preserve batch atomicity, dry-run rollback, existing terminal guards and normal active-item constraints. An unknown, stale, unauthorized or out-of-scope answer writes no state or lift event.

## Call paths

`src/plangraph/keeper/api_routes.py::_apply_ops` and the existing MCP apply_ops tool must reach the same store operation as the Rust CLI. Bind at server construction before the HTTP thread starts. Cover the batch planner and dispatcher, including preflight, execution and dry run through the authenticated daemon. Follow `rust/plangraph-cli/src/site/keeper_as/router_write.rs` for selected profile and `apply_ops` transport.

## Reuse

Reuse batch auth, route, dry run, state locking and audit. Use the protected decision authority from the GO-read port after it lands, or the approved existing verified answer seam as decided below. `src/plangraph/keeper/events.py::fold` defines the current replay boundary.

## Tests

`operator_answer_clears_both_flags_and_audits_one_event` verifies show/snapshot flags, actor, D-id and one event after a live fixture op. `lift_refuses_missing_unrelated_and_non_operator_answers` proves atomic refusal. `lift_requires_router` exercises L1, oversight and router. `dry_run_and_batch_failure_roll_back_lift` checks no drift across readback or replay.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `operator_answer_clears_both_flags_and_audits_one_event` | `rust/plangraph-cli/tests/keeper_lift_operator_gate.rs` | new |
| X2 | `lift_refuses_missing_unrelated_and_non_operator_answers` | `rust/plangraph-cli/tests/keeper_lift_operator_gate.rs` | new |
| X3 | `lift_requires_router` | `rust/plangraph-cli/tests/keeper_lift_operator_gate.rs` | new |
| X4 | `dry_run_and_batch_failure_roll_back_lift` | `rust/plangraph-cli/tests/keeper_lift_operator_gate.rs` | new |

## Non-goals

Keep the generic `edit` allowlist closed to operator fields. Preserve existing schema for `waits_on_operator` and existing contacts, dependencies and lifecycle state.

For mapped documentation, revise the existing Store table entry for the router gate in `docs/KEEPER.md:186–197` and put additional detail in `docs/keeper-operations.md`. Keep the shared keeper guide at or below its starting line count (994 at this base), including after combining these specs.

## Acceptance

Run the card checks against disposable PostgreSQL and get an authorized live readback that the D-6753 lift clears both flags.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which decision-index record binds an operator answer to this lift? Default proposed: require the protected operator BY field and the authoritative answer link to the target. Option: extend the decision index with an approved structured type and scope if the existing answer predicate only proves decision existence.
- What should a second authorized lift do when the flag is already false? Default proposed: return success with the prior event reference and emit no second event. Option: return an explicit already-lifted refusal.
- Which native event-fold slice should land first? Default proposed: share the native fold and decision authority from their owning items before dispatch. Option: obtain a scoped alternative with replay parity and update the card to the concrete fold files.
