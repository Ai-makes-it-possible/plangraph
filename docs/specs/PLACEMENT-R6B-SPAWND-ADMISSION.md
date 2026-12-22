# PLACEMENT-R6B-SPAWND-ADMISSION

plan_source: Supplied item contract for plangraph:PLACEMENT-R6B-SPAWND-ADMISSION, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 36b064948534b9ee64aa519734bbcdd7304dd6a86fc65d490c1a2f96300c3aef
tree SHA-256: 0af21156f07c87cf603a2162e250c008423fc39eb386f0f9733189e0865e07e7
evidence_after_deploy: On the scoped SHA, capture one local writer run with pending, bound, group end, bundle and final publication receipts. Record daily queue wait per parent, admission refusals, incomplete kills and finalizer outcomes through the approved canary interval.

## Objective

Complete launch-wide admission and verify the local Rust writer canary.

## Decision sources

Rev 6.4 R6B, D-2706, D-3813 and D-6806 require one admission decision shared by CLI, MCP and compatibility launches. S1A's landed singleton bind, S1B's group barrier, S2A's aging and S2B's compatibility handoff supply the implementation prerequisites. The remaining contract is the full admit/bind/exec/release door, cross-parent fairness, kill-incomplete retention and the local writer canary. The admission producer owns the 60-second pending TTL. A pending grant binds once to the exact run; PID, start identity and execution group own the bound lifetime. OpenCode and Claude consume the same capacity.

Q1. What is the maximum wait for a second parent's first eligible run under contention? The proposed default is to bound it to the first release where the run fits its full hard-resource constraints and is first by the approved fairness policy. Confirm an elapsed-time SLO if one is required.
Q2. Which writer role and host carry the live canary? Choose between one authorized implement lane or another named writer lane. The proposed default is one implement lane approved in the scoped GO.

## State and ownership

Queue on disk floor, an occupied worktree or host cap. A refusal or a pending request has no launcher side effect. Expiry releases only pending, unused grants. Bind and exec validate owner and consume the barrier atomically under the existing slot-table lock. Failure before exec releases only on positive no-start proof. Kill-incomplete retains the worktree and slot until positive death and empty-group proof. Preserve uncertain state across daemon restart. The local finalizer owns result publication after execution and keeps its bundle on conflict.

## Call paths

E1. Use the Rust admit, bind, release and exec verbs delivered by S2B at `rust/pg-spawnd/src/cli.rs` and `rust/pg-spawnd/src/main.rs`. Daemon runs reach the same barrier via `rust/pg-spawnd/src/runs.rs::start_prepared`. Extend the shared gate for this card’s hard limits and cross-parent contract. S2B owns the compatibility caller and the initial CLI wiring.
E2/E4. Apply queue and release invariants through `rust/worker-core/src/run/supervisor.rs`.
E3. Use the native writer path and the existing finalizer in `rust/worker-core/src/run/finalize.rs` for the local bundle and publication receipt.

## Reuse

Keep the landed S1A record-before-ticket, positive-death restart proof and shared slot accounting. Keep R5 finalization and local blob handling. No remote second owner is required for the canary.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/tests/placement_admission.rs`, `launch_barrier_refuses_missing_forged_or_consumed_grant` drives admit, bind, exec and release through the installed binary.
- **E2**, new test in a changed file, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `host_policy_queues_by_disk_worktree_cap_and_parent` drives daemon admission with mixed parents and limits.
- **E3**, new test in a changed file, `rust/pg-spawnd/tests/native_writer_mcp.rs`, `writer_canary_finalizes_through_local_result_store` drives one local writer with a fixture remote and local bundle.
- **E4**, new test in a changed file, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `incomplete_kill_keeps_worktree_until_process_exit` drives supervisor kill timeout followed by confirmed process exit.

## Non-goals

Sequence shared admission files S1B, S2A, S2B, then this completion card. R7 owns remote broker execution and finalization leases. The individual S1B/S2A/S2B cards own their remaining implementation details.

Document this cut in `docs/spawner/DAEMON-ADMISSION.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test placement_admission --test native_writer_mcp && cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib run::supervisor::admission_tests` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.
