# LE-KEEPER-CANCEL-HOLDS-THE-GLOBAL-LOCK-WHILE-IT-VALIDATES-THE-WHOLE-GRAPH

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-CANCEL-HOLDS-THE-GLOBAL-LOCK-WHILE-IT-VALIDATES-THE-WHOLE-GRAPH` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 98a64c607449232ffdcd226b66268472f09b2463974adc74fe1c20ea400dee37
- tree SHA-256. 24656af9e055df705f2e090825b0f00d666157826b2967da4d6f3fa1c7c58b53
- evidence_after_deploy. For two hours after authorized deployment, retain the Keeper invocation and journal bounds. Check for `keeper: lock_hold holder=cancel` and `keeper: lock_wait` rows with `holder=cancel` above two seconds. Use `request_timing` for the cancel request's own wait and hold measurements (`src/plangraph/keeper/timing.py:47–63,105–108,374–398`).

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Remove full-graph validation from the keeper's global cancel request lock without committing against stale graph state.

## Decision sources

`src/plangraph/keeper/store_verbs.py::_cancel` calls `_all_items` and `_validate_change` before writing, under the HTTP request timer at `src/plangraph/keeper/api.py:173`. The existing state and epoch check covers the target only. The validator in `src/plangraph/keeper/store_support.py::_validate_change` rejects touched existing and new findings except `depends_on_cancelled`; preserve the D-id repair rules in `src/plangraph/keeper/store_verbs.py::_cancel_repairs`.

## State and ownership

Capture a coherent full graph on a separate committed read connection and build the Rust validation and repair plan while the request lock is parked. Reacquire the writer lock, authenticate/recheck the principal and terminal/epoch guards, then verify an authoritative snapshot fence inside the same transaction as the mutation. The fence must cover graph inputs changed by any writer, including dependent state and edge changes. If it changed, discard the proof and retry from a new snapshot under a bound, or return conflict without mutation. Keep the event-before-terminal-row ordering and settle edge repair, waiver and lease clearing atomically. An exception must roll back the transaction even when called through native bindings.

## Call paths

`plangraph keeper --as ROLE cancel` and direct HTTP go through `src/plangraph/keeper/api.py:586`. Install the native cancellation flow at server construction before its HTTP thread starts. `src/plangraph/keeper/store_ops.py::_execute_ops` owns transactional apply_ops and its final validation. Retain batch semantics and settle legacy path ownership in the question below.

## Reuse

Follow `src/plangraph/keeper/snapshot_io.py::write_snapshot` for releasing the global lock and `src/plangraph/keeper/timing.py::outside_request_lock` for request timing. The suspended block uses its own read connection and never accesses the writer connection. Reuse the same semantic graph validation for direct and batch when their owning Rust port is available.

## Tests

`cancel_large_graph_lets_whoami_return` populates at least 5,000 items, signals when validation starts, measures a parallel Whoami under 1 s and all global request-lock holds for cancel under 250 ms. `cancel_refuses_or_retries_concurrent_dependent_mutation` deterministically changes a dependent edge or state between validation and commit, then asserts no stale write. `cancel_preserves_epoch_and_repair_semantics` compares superseded and ordinary cases, including previously present findings, kept edges and review waiver removal. Check event shape and rollback through the production daemon.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `cancel_large_graph_lets_whoami_return` | `rust/plangraph-cli/tests/keeper_cancel_lock.rs` | new |
| X2 | `cancel_refuses_or_retries_concurrent_dependent_mutation` | `rust/plangraph-cli/tests/keeper_cancel_lock.rs` | new |
| X3 | `cancel_preserves_epoch_and_repair_semantics` | `rust/plangraph-cli/tests/keeper_cancel_lock.rs` | new |

## Non-goals

Keep authorization and cancellation behavior for unrelated valid requests. Scope timing acceptance to the standalone cancel verb and keep the existing all-or-none apply_ops contract.

For mapped documentation, replace existing locking and CLI timing prose in place in `docs/KEEPER.md:165–172,547–555` and put additional detail in `docs/keeper-operations.md`. Keep the shared keeper guide at or below its starting line count (994 at this base), including after combining these specs.

## Acceptance

Run the card command and check both request timings and holder-attributed lock journal lines. Require named log rows and the two-hour authorized production readback from the header.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which snapshot fence already covers every cancellation graph input? Default proposed: use a verified existing revision only if every graph mutation advances it transactionally. Option: add an approved PostgreSQL graph revision/fence as a prerequisite and amend the card for its real files. State/epoch of the target alone cannot establish parity.
- How should batch cancel keep a single implementation while preserving final batch validation? Default proposed: move the shared mutation and repair helper to Rust, with standalone prevalidation and the batch's authoritative final validation as separate callers. Option: block standalone dispatch on the native apply_ops cutover if the shared helper cannot be wired under the frozen-Python rule.
