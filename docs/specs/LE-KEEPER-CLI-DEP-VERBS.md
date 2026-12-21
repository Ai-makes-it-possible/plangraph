# LE-KEEPER-CLI-DEP-VERBS

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-CLI-DEP-VERBS` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. a4073e84e5ac1118454886acbb78fd050ad441c2514c6b66fada86c7aef17be0
- tree SHA-256. 897e836813ba73a8f53f25d9a2505f6d2bd601032827593c08a2c6cfdcbeb7e7
- evidence_after_deploy. Capture the existing apply_ops batch event on a disposable keeper with the router actor and decision reference.

Implementation follows D-7207. The D-7358 valve allows at most ten changed Python lines per pull request and applies only to an approved merge blocker. Any remaining compatibility handoff needs the applicable authorization before implementation.

## Objective

Expose the keeper's existing add_dep and remove_dep operations as discoverable Rust CLI verbs.

## Decision sources

`src/plangraph/keeper/api_routes.py::_apply_ops` forwards batches to the store. `store_ops.py::_check_op_shape` validates a batch ref and per-role operation, `::_dep_op` handles the edge, and `::_final_validation` preserves graph checks. The router's required D-id is serialized as `batch_ref`.

## State and ownership

The keeper transaction owns the edge change, audit and validation. The CLI sends exactly one mutation per call and preserves the server's refusal and no-op result. Parse and reject a missing or malformed D-id before issuing a request.

## Call paths

`plangraph keeper --as ROLE` selects the native verbs and forwards through the authenticated profile. Preserve `pg` invocation through its existing installed entry path, subject to its compatibility question below. Route to the same POST apply_ops operation as the existing MCP transport.

## Reuse

Use the client and timeout convention from `rust/plangraph-cli/src/site/keeper_as/router_write.rs`. Reuse dependency validation, role decisions and audit on the server, including the existing oversight refusal for remove_dep.

## Tests

`router_remove_dep_records_batch_ref` drops an edge and reads the event. `l1_remove_dep_is_forbidden` and `oversight_remove_dep_is_forbidden` assert unchanged edges. `add_dep_refuses_a_cycle` drives the CLI against a real graph fixture. `both_verbs_send_exactly_one_operation` checks the request and validation before transport.

## Non-goals

Keep server ops, graph rules and permissions unchanged. Expose neither generic batch mutation flags nor a new route.

## Acceptance

Run the card checks, then require green CI and review ACCEPT.

## Open questions

- Which D-id CLI syntax should be canonical? Default proposed: `add-dep KEY DEP --decision D-ID` and the same flag for remove. Option: a required trailing positional D-ID.
- How is `pg` installed on the router today? Default proposed: verify the `pg` invocation resolves to the Rust keeper dispatcher and document both names. Option: if a legacy entry point still owns it, migrate that entry point with an authorized one-line delegation and update the card before dispatch.
