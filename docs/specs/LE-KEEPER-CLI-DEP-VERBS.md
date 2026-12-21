# LE-KEEPER-CLI-DEP-VERBS

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-CLI-DEP-VERBS` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. c1dea57d414e6ec82c5f26bf3b30c285663e67cb04e480e03a51c40e4b12b9c7
- tree SHA-256. 0177430694902462d0d47471f590357b7de45f5bc7c8263d83f37c4ea979c153
- evidence_after_deploy. Capture the existing apply_ops batch event on a disposable keeper with the router actor and decision reference.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Expose the keeper's existing add_dep and remove_dep operations as discoverable Rust CLI verbs.

## Decision sources

`src/plangraph/keeper/api_routes.py::_apply_ops` forwards batches to the store. `store_ops.py::_check_op_shape` validates a batch ref and per-role operation, `::_dep_op` handles the edge, and `::_final_validation` preserves graph checks. The router's required D-id is serialized as `batch_ref`.

## State and ownership

The keeper transaction owns edge changes, audit and validation. The existing router path discards `batch_ref` at `src/plangraph/keeper/store_ops.py:346–347`, and its edit emits `item_defined` through `store_create.py:730` and `store_input.py::_defined_payload`. Extend the Rust dispatcher binding for router dependency operations to carry the supplied D-id into that existing event payload as `batch_ref`. Use request-local operation context around the existing edit/event call so the event still records the authenticated actor, normal edited fields and sequence. Restore context on every exit, including failures and rollback. No-ops keep their existing event-free result. The CLI sends one op and refuses a missing or malformed D-id before transport.

## Call paths

`plangraph keeper --as ROLE` selects the native verbs and forwards through the authenticated profile. Preserve `pg` invocation through its existing installed entry path, subject to its compatibility question below. Route to the same POST apply_ops operation as the existing MCP transport. Install the native audit binding before the server starts its HTTP thread. Direct apply_ops callers use the same router audit when a batch ref is present. Preserve existing direct-call behavior when it is omitted.

## Reuse

Use the client and timeout convention from `rust/plangraph-cli/src/site/keeper_as/router_write.rs`. Reuse dependency validation, role decisions and audit on the server, including the existing oversight refusal for remove_dep.

## Tests

`router_remove_dep_records_batch_ref` drops an edge and reads the single committed definition event to check the router actor and D-id. `dependency_audit_is_atomic_and_scoped` proves that cycle refusal, dry run, no-op and later batch rollback emit no committed dependency event and that the D-id is never copied to an unrelated event. `l1_remove_dep_is_forbidden` and `oversight_remove_dep_is_forbidden` assert unchanged edges. `add_dep_refuses_a_cycle` drives the CLI against a real graph fixture. `both_verbs_send_exactly_one_operation` checks the request and validation before transport.

## Non-goals

Keep the existing dependency operations, graph rules, permissions and replay behavior. The only server contract addition is audit metadata on a changed dependency's existing event. Keep the existing apply_ops route and the existing oversight and granted-L1 audit paths.

## Acceptance

Run the card checks, then require green CI and review ACCEPT.

## Open questions

- Which D-id CLI syntax should be canonical? Default proposed: `add-dep KEY DEP --decision D-ID` and the same flag for remove. Option: a required trailing positional D-ID.
- How is `pg` installed on the router today? The proposed default verifies that `pg` resolves to the Rust dispatcher and documents both names. If a legacy launcher owns it, scope its Rust cutover before dispatch.
