# BATCH-CARD-STARTS-ON-ANOTHER-COMPUTER

- plan_source. SHA-256 14850d89ea87ad48be8db36d851a8e16d3f7713d90cd3bbdee034d19481097ab of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 60064a554cb63337e7f4fe4090165eb5f516f80e3a29313b7ea04eeb2c0a0bf3
- tree SHA-256. 7735e10b76679bd7422324571be4cbad0588e759080d8f855dd44ee768c3cfb7
- evidence_after_deploy. After authorized rollout, launch one pinned batch and read back the same run ID on both computers and release of its target-acquired epochs.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Start an explicitly pinned Linux batch on its registered target under one durable run ID.

## Decision sources

Source summary. Pipeline-plan-1307 and D-7875. Main removed forwarding, with candidate code and review findings retained at 6b4e173e5 and efc46b31d.

seat_spawn.py::admit probes lane admission at line 273. lane_admit.rs::check_batch_placement refuses a foreign card.host there, before the placement-selected refusal at line 539.

## State and ownership

Forward only a native-codex implement batch without supplied epochs. Resolve card.host against the registry, require a registered remote-enabled Linux host and SSH route, and map the registered repository identity to the target checkout. Refuse options the native path cannot preserve, including an explicit caller checkout. Bind the immutable request, target, run ID, protocol and target boot identity before transport. The target checks these bindings and sandbox policy inside the loaded launcher before it claims.

Persist origin intent before transport. The target owns registration and the release of any epochs it acquires. Reply by 55 seconds within overflow.py::lane_admit's 60-second limit. Stop new target work by 40 seconds, reserve 10 seconds for rollback and five seconds for origin readback and reply. Translate the cutoffs from the target's suspend-aware uptime sample, including time in transit, and intersect with the local registration and rollback cutoffs. Recheck after durable takeover. Return the normal receipt for a known result, or a durable unconfirmed receipt with the same ID and wait command. Reconcile by that ID and never retry on another host or overwrite a started receipt with a refusal.

## Call paths

- E1. Replace the existing Python call line in seat_spawn.py::admit at the early placement probe. Send the real prompt, placement={} and a versioned pin-forward option envelope containing role, cwd, run_worktree, model, leg, override, benchmark, no-fallthrough and wait controls as JSON values. Derive only these fields from options and refuse unsupported non-default values instead of serializing internal planner objects. Use the local sentinel only when no forwarding was attempted. A target launch takes its repository and worktree from the registered mapping through overflow.py::lane_admit. Continue local admission on ["batch-placement-checked"]. Return the Rust run receipt through admit_spawn for any forwarded result. The adapter propagates Rust errors and older binaries still refuse a foreign pin. In lane_admit.rs::execute_with, recognize the pin-forward request and branch before the foreign-pin refusal, then validate and start through the target Rust launcher, native_writer_registration.rs::register and native_writer_handoff.rs::handoff. Retain the target-side fence for unbound requests.

## Reuse

Use the transport and boot-clock code from lane_admit_forward.rs in 6b4e173e5 where applicable, with rollback findings from efc46b31d. Reuse the current native owner lookup and registration. Map lane_admit_forward.rs, lane_admit_forward_tests.rs and overflow_placed_base/forwarding.rs to docs/placement-rules.md.

## Tests

- X1. E1, changed. cargo target pg-spawnd::overflow_placed_base::forwarded_batch_lost_reply_reconciles_real_target_and_claim. Asserts B1's result. Use the early Python probe and real Rust adapter with fixture transport to drop the launch reply. Assert one target writer, no origin claim, observation by the same ID and release of target epochs.
- X2. E1, changed. cargo target pg-spawnd::overflow_placed_base::forwarded_batch_refuses_before_start_or_after_target_sleep. Asserts B1's result. Exercise the old binary, unbound incoming request, boot change, suspend and the reply budget. Keep existing placement-selected and queued refusal cases.

## Non-goals

Automatic placement, queues and feeder-picked starts follow the explicit-pin path in separate items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One explicitly pinned batch starts on its target and can be reconciled after a lost reply. | X1 X2 |
