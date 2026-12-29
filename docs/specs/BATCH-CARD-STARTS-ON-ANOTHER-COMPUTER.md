# BATCH-CARD-STARTS-ON-ANOTHER-COMPUTER

- plan_source. SHA-256 14850d89ea87ad48be8db36d851a8e16d3f7713d90cd3bbdee034d19481097ab of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. cc32b3b4aa3d8233e90661861cb8540bbdd3661cebf6562a7d92588a032cb0c1
- tree SHA-256. d0d3a0c457396e629d33f7c81eb191b7ac25b148511c7c5bd48ec8f9385eb44d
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

The installed Python adapter `overflow.py::lane_admit` stops the Rust process at 60 seconds. The Rust forwarding verb returns a structured result by 55 seconds from entry, including placement, SSH and reconciliation. Stop new launch work at 40 seconds, reserve 10 seconds within the original attempt for target rollback, and reserve the remaining five seconds for caller readback and reply. Derive the destination's suspend-aware cutoffs from the remaining budget and its boot-clock sample. In `native_writer_registration.rs::register` intersect the regular work and rollback deadlines with those forwarded cutoffs. The 155-second local registration cap still applies to local calls. Save the origin's intent and run ID before sending the request, and return `unconfirmed` with that ID if bounded readback cannot confirm the target result. `pg-spawnd wait` follows that same ID after the synchronous reply.

## State and ownership

The destination owns the registration and monotonic run transition; an early sandbox refusal also writes a fenced receipt under the forwarded ID using the Rust target launcher. A refusal cannot replace a running owner record. The target owns releases only for epochs it acquired, within the remaining original budget. After a lost or late reply query the same run ID through the existing owner lookup and let the existing recovery reconcile stranded handoffs. A caller treats unreachable ownership as pending until resolved. Retain existing caller-owned claim semantics.

## Call paths

- E1. Restore `rust/pg-spawnd/src/lane_admit_forward.rs::execute` and `forward_with` from 6b4e173e5 where they fit. Replace the batch-only remote refusal in `lane_admit.rs` with that entry point, wiring named-host admission and the target launcher. In `rust/pg-spawnd/src/spawn.rs::spawn`, resolve an explicit foreign host through the same forwarder. Keep `check_batch_placement` as the target-side fence for unbound incoming requests. Replace the placement-selected refusal in `src/plangraph/spawner/seat_spawn.py::admit` with one D-7207 forwarding line through `overflow.py::lane_admit`, passing the original immutable card, prompt, launch options and queued run identity as one request. Rust owns queue settlement and the return value. A legacy Rust reply lacking the forwarding protocol fails closed. Use `native_writer_registration.rs::register` and `native_writer_handoff.rs::handoff`. Reuse existing placement and SSH transport.

## Reuse

Use `native_writer_registration.rs::check_supervisor_cutoff` and `supervisor_rollback_deadline`, and native owner polling for lost replies. The feeder-pick paths of open PR #1809 are absent at the pinned base and the locally available main ref. This packet implements and tests ordinary forwarding through `forward_with` and the target admission entry point. Apply D-7853/D-7854 in the pick change if it retains the D-7852 exception. The pick consumer must feed the immutable pick/card and current claim epoch into the same forwarder.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/pg-spawnd/src/lane_admit_forward.rs` maps to `docs/placement-rules.md`. `rust/pg-spawnd/src/lane_admit_forward_tests.rs` maps to `docs/placement-rules.md`. `rust/pg-spawnd/tests/overflow_placed_base/forwarding.rs` maps to `docs/placement-rules.md`.

## Tests

- X1. E1, changed. cargo target pg-spawnd::overflow_placed_base::forwarded_batch_lost_reply_reconciles_real_target_and_claim. Asserts B1's real target launcher with dropped and late replies, at most one writer with settled target receipt and no held self-acquired epoch after completion.
- X2. E1, changed. cargo target pg-spawnd::overflow_placed_base::forwarded_batch_refuses_before_start_or_after_target_sleep. Asserts B1's old loaded executable, sandbox refusal before Rust registration, sleep across cutoff and late compensation share the same ID and cannot overwrite a started receipt. Drive the 60-second adapter with a target registration fixture whose normal budget exceeds 60 seconds. Verify Rust replies within 55 seconds and an unconfirmed reply remains observable by ID. In `overflow_placed_base.rs::batch_cards_start_only_on_the_calling_computer` replace the placement, pinned and queued refusal expectations with one named Rust forward, zero caller-side claims and settlement under the same run ID. Keep the legacy unbound incoming case refused before claim or start.

## Non-goals

Local admission, Windows and multi-item batch behavior stay with their existing items. Serves `WISH-PIPELINE-RUNS-BY-ITSELF`. The chain is placement, owner-bound admission, target start and terminal release.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Run a forwarded batch under one durable run ID, with one target writer and bounded claim recovery when the launch reply is lost. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
