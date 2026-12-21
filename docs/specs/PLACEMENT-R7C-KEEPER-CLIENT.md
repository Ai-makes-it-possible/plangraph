# PLACEMENT-R7C-KEEPER-CLIENT

plan_source: Supplied item contract for plangraph:PLACEMENT-R7C-KEEPER-CLIENT, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 5e77ccfacc9160b8d8f0d16666b6cd95d542e69789af6579048795562413092d
tree SHA-256: 48cd92f26ee55b9a19061a68c3f9d90b9958785af20ef8a0f8d2eeea9907797c
evidence_after_deploy: After R6B, R7B and TEMPORAL-G2-HOLD, attach an authorized exact-SHA run with a stale generation denied, an empty-group cancel acknowledgement and publication read-back by a replacement finalizer. Require two independent non-writer families and judge for the live step.

## Objective

Fence remote execution and publish implement results through a keeper-backed finalizer lease.

## Decision sources

Rev 6.4 R7C, D-6329 and the R7B broker contract govern the lease. Use the current attempt, generation and daemon identity from the broker. Recheck R7B policy locally before R6B admission. Renewal, status, record, salvage and cancellation acknowledgement each check the current generation at mutation time. A writer with an expired execution lease becomes unknown, without automatic requeue.

Q1. Who can take over finalization after a lease expires? Choose between the approved keeper-delegated replacement role, or a named operator-authorized finalizer from broker policy. The proposed default is the delegated replacement specified by the approved R7B policy. Require an explicit policy entry before rollout.

## State and ownership

The execution daemon holds the attempt lease and the proven local process-group identity. Retain an unknown or nonempty group after a kill timeout. Acknowledging cancellation requires positive empty-group proof and a current generation. Persist execution and publication as separate projections. The keeper finalization row owns finalizer generation, sealed bundle, expected old ref and append-only step evidence. At takeover reconcile expected Git refs and the PR with that evidence before repeating any step. Takeover claims only after the predecessor is fenced. A lease check alone cannot revoke an external write already in flight. Persist the effect intent before calling out, use expected-ref compare-and-set or the existing PR action receipt, and reconcile any unsettled predecessor effect by read-back before sending another write. Stale finalizers cannot advance the keeper row. On conflict retain the bundle and expose the conflict without marking published.

## Call paths

E1/E2. Start the keeper poll client from `rust/pg-spawnd/src/serve.rs`, revalidate the broker binding at `rust/pg-spawnd/src/placement.rs` and carry the immutable attempt and generation from `rust/pg-spawnd/src/runs.rs` into the monitor. Store cancellation intent before acting. In `rust/worker-core/src/run/monitor.rs:270` and the later survivor wait, publish a durable proof tied to the same attempt and execution group only once the real stop result confirms emptiness. Establish the never-started case from the durable pre-exec evidence before publishing that distinct proof. `rust/worker-core/src/run/group.rs::stop_group` preserves survivor and uncertain outcomes. The client reads the proof and acknowledges through the fenced broker client. On retry, recheck generation and reuse the same proof and acknowledgement receipt.
E3. Wrap the R5 finalizer entry in `rust/worker-core/src/run/finalize.rs` with the current-generation keeper step contract. Keep effect read-back separate from a lease renewal.
E4. Read durable publication state through `rust/pg-spawnd/src/jobs.rs`, `rust/pg-spawnd/src/run_query_cli.rs` and `rust/pg-spawnd/src/tools.rs::dispatch`. Implement wait/result succeeds only after published. Explicit execution_result returns the sealed execution bundle earlier. Keep the local and non-implement projection compatible.

## Reuse

Use existing local group proof and the R5 finalization mechanics in `rust/worker-core/src/finalize.rs`. The broker is the synchronous generation authority at each fenced transition. Preserve the R7B single-live-attempt rule. A test must invalidate the old generation while its daemon is still alive.

## Tests

- **E1**, changed, `rust/pg-spawnd/tests/placement_jobs.rs`, `keeper_client_fences_every_stale_execution_write` drives daemon poll, renew, record, salvage and cancel-ack.
- **E2**, changed, `rust/pg-spawnd/tests/placement_jobs.rs`, `keeper_cancel_waits_for_proof_and_expiry_remains_unknown` drives remote cancellation with a real fixture group that outlives the kill timeout, then empties. Assert zero acknowledgements while it survives, one idempotent acknowledgement after durable proof, and no requeue on lease expiry.
- **E3**, changed, `rust/pg-spawnd/tests/placement_jobs.rs`, `replacement_finalizer_reconciles_durable_steps_and_preserves_conflict_blob` drives authorized takeover at each publication boundary.
- **E4**, changed, `rust/pg-spawnd/tests/placement_jobs.rs`, `implement_wait_and_result_require_published_state` drives CLI and MCP queries before and after publication.

## Non-goals

Do not introduce a second queue or auto-retry uncertain writers. R7B owns credential issuance and the initial serving deployment.

Document this cut in `docs/spawner/KEEPER-LEASE.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `test -f rust/pg-spawnd/src/keeper_broker.rs && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test placement_jobs` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Resolve each docs-map placeholder before writer scope is installed. Derive the canonical filename from the corresponding source pattern using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. New patterns cover `rust/pg-spawnd/src/keeper_job_client.rs`. Map to the affected documentation already listed in the write set.

R7B must land before R7C is admitted. The broker contract is a required read input and the card gates on its presence. All broker route and schema edits belong to R7B.
