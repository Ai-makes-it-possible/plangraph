# LE-KEEPER-CLI-DEP-VERBS

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-CLI-DEP-VERBS` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 732fab5039076a232ff06994e0fb9ba8414b7353a875e3a0317237b5e5c23168
- tree SHA-256. 6e19fe129e6fa9a7a7b9d75cc98052fdd9105b1fff7dedb296126291de8933e4
- evidence_after_deploy. Capture the existing apply_ops batch event on a disposable keeper with the router actor and decision reference.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Expose the keeper's existing add_dep and remove_dep operations as discoverable Rust CLI verbs.

## Decision sources

`src/plangraph/keeper/api_routes.py::_apply_ops` forwards batches to the store. `src/plangraph/keeper/store_ops.py::_check_op_shape` validates a batch ref and per-role operation, `::_dep_op` handles the edge, and `::_final_validation` preserves graph checks. Only the standalone router dependency verbs send the required D-id as the whole request `batch_ref`. Ordinary file batches keep their opaque source reference and use the existing batch transport (`docs/BATCH.md:109–110`, `tools/apply_batch.py:198`, `tools/apply_batch_atomic.py:18`, `src/plangraph/keeper/store_ops.py:420–429`).

## State and ownership

The keeper transaction owns edge changes, audit and validation. The existing router path discards `batch_ref` at `src/plangraph/keeper/store_ops.py:346–347`, and its edit emits `item_defined` through `src/plangraph/keeper/store_create.py:730` and `src/plangraph/keeper/store_input.py::_defined_payload`. In an authenticated router request with exactly one dependency op, recognize only a whole, valid D-id in `batch_ref` as the standalone decision reference and carry it into the event as `decision_id`. Treat other refs as opaque batch provenance. Preserve the file-batch request value and its existing audit path unchanged, including a source reference containing D-id-like text. An unrecognized or absent ref on a direct legacy request adds no `decision_id`. Use request-local operation context around the existing edit/event call so the event still records the authenticated actor, normal edited fields and sequence. Restore context on every exit, including failures and rollback. No-ops keep their existing event-free result. The CLI sends one op and refuses a missing or malformed D-id before transport.

## Call paths

`plangraph keeper --as ROLE` selects the native verbs and forwards through the authenticated profile. Preserve `pg` invocation through its existing installed entry path, subject to its compatibility question below. Route to the same POST apply_ops operation as the existing MCP transport. Install the native audit binding before the server starts its HTTP thread. Direct apply_ops callers get the same decision metadata only for the single-op, exact-D-id case. Preserve ordinary file-batch and unreferenced direct calls.

## Reuse

Use the client and timeout convention from `rust/plangraph-cli/src/site/keeper_as/router_write.rs`. Reuse dependency validation, role decisions and audit on the server, including the existing oversight refusal for remove_dep.

## Tests

`router_remove_dep_records_decision_id` drops an edge and reads the single committed definition event to check the router actor and `decision_id`. `file_batch_preserves_opaque_source_ref` verifies that a file batch carries its original ref, including a D-id-like basename, without deriving a decision from it. `dependency_audit_is_atomic_and_scoped` proves that cycle refusal, dry run, no-op and later batch rollback emit no committed dependency event and that the D-id is never copied to an unrelated event. `l1_remove_dep_is_forbidden` and `oversight_remove_dep_is_forbidden` assert unchanged edges. `add_dep_refuses_a_cycle` drives the CLI against a real graph fixture. `both_verbs_send_exactly_one_operation` checks the request and validation before transport.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `router_remove_dep_records_decision_id` | `rust/plangraph-cli/tests/keeper_dependency_cli.rs` | new |
| X2 | `file_batch_preserves_opaque_source_ref` | `rust/plangraph-cli/tests/keeper_dependency_cli.rs` | new |
| X3 | `dependency_audit_is_atomic_and_scoped` | `rust/plangraph-cli/tests/keeper_dependency_cli.rs` | new |
| X4 | `l1_remove_dep_is_forbidden` | `rust/plangraph-cli/tests/keeper_dependency_cli.rs` | new |
| X5 | `oversight_remove_dep_is_forbidden` | `rust/plangraph-cli/tests/keeper_dependency_cli.rs` | new |
| X6 | `add_dep_refuses_a_cycle` | `rust/plangraph-cli/tests/keeper_dependency_cli.rs` | new |
| X7 | `both_verbs_send_exactly_one_operation` | `rust/plangraph-cli/tests/keeper_dependency_cli.rs` | new |

## Non-goals

Keep the existing dependency operations, graph rules, permissions and replay behavior. The only server contract addition is audit metadata on a changed dependency's existing event. Keep the existing apply_ops route and the existing oversight and granted-L1 audit paths.

For mapped documentation, revise the existing CLI verb summary in place in `docs/KEEPER.md:547–553` and put additional detail in `docs/BATCH.md`. Keep the shared keeper guide at or below its starting line count (994 at this base), including after combining these specs.

## Acceptance

Run the card checks, then require green CI and review ACCEPT.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which D-id CLI syntax should be canonical? Default proposed: `add-dep KEY DEP --decision D-ID` and the same flag for remove. Option: a required trailing positional D-ID.
- How is `pg` installed on the router today? The proposed default verifies that `pg` resolves to the Rust dispatcher and documents both names. If a legacy launcher owns it, scope its Rust cutover before dispatch.
