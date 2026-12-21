# PLACEMENT-R7C-KEEPER-CLIENT

plan_source: Supplied item contract for plangraph:PLACEMENT-R7C-KEEPER-CLIENT, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 2fdf65856603742c91d9586d9dd4423eda76302fd260c9590118777979121a1a
tree SHA-256: 8a09f3cc7bf2fc568490d5d3e521a9242fbac7f740066eabc67d2e2347b13ccf
evidence_after_deploy: After R6B, R7B and TEMPORAL-G2-HOLD, attach an authorized exact-SHA run with a stale generation denied, an empty-group cancel acknowledgement and publication read-back by a replacement finalizer. Require two independent non-writer families and judge for the live step.

## Objective

Fence remote execution and publish implement results through a keeper-backed finalizer lease.

## Decision sources

Rev 6.4 R7C, D-6329 and the R7B broker contract govern the lease. Use the current attempt, generation and daemon identity from the broker. Recheck R7B policy locally before R6B admission. Renewal, status, record, salvage and cancellation acknowledgement each check the current generation at mutation time. A writer with an expired execution lease becomes unknown, without automatic requeue.

Q1. Who can take over finalization after a lease expires? Choose between the approved keeper-delegated replacement role, or a named operator-authorized finalizer from broker policy. The proposed default is the delegated replacement specified by the approved R7B policy. Require an explicit policy entry before rollout.

## State and ownership

The execution daemon holds the attempt lease and the proven local process-group identity. Retain an unknown or nonempty group after a kill timeout. Acknowledging cancellation requires positive empty-group proof and a current generation. Persist execution and publication as separate projections. The keeper finalization row owns finalizer generation, sealed bundle, expected old ref and append-only step evidence. At takeover reconcile expected Git refs and the PR with that evidence before repeating any step. Takeover claims only after the predecessor is fenced. A lease check alone cannot revoke an external write already in flight. Persist the effect intent before calling out, use expected-ref compare-and-set or the existing PR action receipt, and reconcile any unsettled predecessor effect by read-back before sending another write. Stale finalizers cannot advance the keeper row. On conflict retain the bundle and expose the conflict without marking published.

## Call paths

E1/E2. Start the keeper poll client from `rust/pg-spawnd/src/serve.rs`, revalidate the broker binding at `rust/pg-spawnd/src/placement.rs` and carry current generation through R6B launch and monitor. Store cancellation intent before acting, then acknowledge through the same fenced client.
E3. Wrap the R5 finalizer entry in `rust/worker-core/src/run/finalize.rs` with the current-generation keeper step contract. Keep effect read-back separate from a lease renewal.
E4. Read durable publication state through `rust/pg-spawnd/src/jobs.rs`, `rust/pg-spawnd/src/run_query_cli.rs` and `rust/pg-spawnd/src/tools.rs::dispatch`. Implement wait/result succeeds only after published. Explicit execution_result returns the sealed execution bundle earlier. Keep the local and non-implement projection compatible.

## Reuse

Use existing local group proof and the R5 finalization mechanics in `rust/worker-core/src/finalize.rs`. The broker is the synchronous generation authority at each fenced transition. Preserve the R7B single-live-attempt rule. A test must invalidate the old generation while its daemon is still alive.

## Tests

- **E1**, new, `rust/pg-spawnd/tests/placement_jobs.rs`, `keeper_client_fences_every_stale_execution_write` drives daemon poll, renew, record, salvage and cancel-ack.
- **E2**, new, `rust/pg-spawnd/tests/placement_jobs.rs`, `keeper_cancel_waits_for_proof_and_expiry_remains_unknown` drives remote cancellation and lease expiry with a fixture process group.
- **E3**, new, `rust/pg-spawnd/tests/placement_jobs.rs`, `replacement_finalizer_reconciles_durable_steps_and_preserves_conflict_blob` drives authorized takeover at each publication boundary.
- **E4**, new, `rust/pg-spawnd/tests/placement_jobs.rs`, `implement_wait_and_result_require_published_state` drives CLI and MCP queries before and after publication.

## Non-goals

Do not introduce a second queue or auto-retry uncertain writers. R7B owns credential issuance and the initial serving deployment.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test placement_jobs` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Resolve each docs-map placeholder before writer scope is installed. Derive the canonical filename from the corresponding source pattern using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. New patterns cover `rust/pg-spawnd/src/keeper_job_client.rs`. Map to the affected documentation already listed in the write set.

Rebase after the prerequisite introduces `rust/pg-spawnd/src/keeper_broker.rs`. Recheck the scope against that landed path before dispatch.
