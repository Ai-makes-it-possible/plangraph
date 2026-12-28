# BATCH-CARD-STARTS-ON-ANOTHER-COMPUTER

- plan_source. SHA-256 14850d89ea87ad48be8db36d851a8e16d3f7713d90cd3bbdee034d19481097ab of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. f25f8519211f34713961e8eaf89016f257fee12989abcb7660ad8f9a9b30a6cf
- tree SHA-256. 506934376ede19506247881e165183d7b8188a9927116ba4e8c6ab2103806afc
- evidence_after_deploy. Start one batch on another host through normal placement, capture both sides of its run identity, and verify its claim is released after completion.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Run a forwarded batch under one durable run ID, with one target writer and bounded claim recovery when the launch reply is lost.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. Caller dispatches through placement. The target claims, starts and reports under the same run ID.

Takes in. Pinned batch card, forward identity and target-clock cutoff.

Gives. One authenticated start/refusal and settled claim ownership.

Replaces. The local-only restriction on eligible forwarded batches.

## Decision sources

Source summary. Pipeline-plan-1307 and D-7875. Main removed forwarding, with candidate code and review findings retained at 6b4e173e5 and efc46b31d.

Bind an immutable card to an authorized destination, request/run ID, serving version and target boot identity before the forwarding call. Verify executable and protocol inside the target launch process before any claim. Validate target uptime against a suspend-aware absolute deadline before takeover and again after its durable write. Distinguish `started`, recorded refusal and `unconfirmed`, and never choose a new host or new ID while the original start may exist.

## State and ownership

The destination owns the registration and monotonic run transition; an early sandbox refusal also writes a fenced receipt under the forwarded ID using the Rust target launcher. A refusal cannot replace a running owner record. The target owns releases only for epochs it acquired, within the remaining original budget. After a lost or late reply query the same run ID through the existing owner lookup and let the existing recovery reconcile stranded handoffs. A caller treats unreachable ownership as pending until resolved. Retain existing caller-owned claim semantics.

## Call paths

- E1. Restore `rust/pg-spawnd/src/lane_admit_forward.rs::execute` and `forward_with` from 6b4e173e5 where they fit. Replace the batch-only remote refusal in `lane_admit.rs` with that entry point, wiring named-host admission and target launcher, `native_writer_registration.rs::register` and `native_writer_handoff.rs::handoff`. Reuse existing placement and SSH transport.

## Reuse

Use `native_writer_registration.rs::check_supervisor_cutoff` and `supervisor_rollback_deadline`, and native owner polling for lost replies. The feeder-pick paths of open PR #1809 are absent at base. If its D-7852 exception is active on the integration base, apply D-7853/D-7854 at its pick consume and target admission functions. Bind the same immutable pick/card to the forwarded identity and reuse the current claim epoch. Confirm exact new paths in the implementation card after that PR. Otherwise exercise regular forwarding only.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/pg-spawnd/src/lane_admit_forward.rs` maps to `docs/placement-rules.md`. `rust/pg-spawnd/src/lane_admit_forward_tests.rs` maps to `docs/placement-rules.md`. `rust/pg-spawnd/tests/overflow_placed_base/forwarding.rs` maps to `docs/placement-rules.md`.

## Tests

- X1. E1, changed. cargo target pg-spawnd::overflow_placed_base::forwarded_batch_lost_reply_reconciles_real_target_and_claim. Asserts B1's real target launcher with dropped and late replies, at most one writer with settled target receipt and no held self-acquired epoch after completion.
- X2. E1, changed. cargo target pg-spawnd::overflow_placed_base::forwarded_batch_refuses_before_start_or_after_target_sleep. Asserts B1's old loaded executable, sandbox refusal before Rust registration, sleep across cutoff and late compensation share the same ID and cannot overwrite a started receipt.

## Non-goals

Local admission, Windows and multi-item batch behavior stay with their existing items. Serves `WISH-PIPELINE-RUNS-BY-ITSELF`. The chain is placement, owner-bound admission, target start and terminal release.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Run a forwarded batch under one durable run ID, with one target writer and bounded claim recovery when the launch reply is lost. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
