# LE-QUEUED-NATIVE-SPAWN-LOSES-ITS-QUEUE-OWNER

- plan_source. Keeper item `plangraph:LE-QUEUED-NATIVE-SPAWN-LOSES-ITS-QUEUE-OWNER` (batch p9sg digest). D-7216 and D-7250 govern the Python bridge. D-7220 keeps feeder production disabled while its own proof is pending.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 216f2d121b2c61d4d76a464d798042f0326b90ef7820079655246bbf42aba275
- tree SHA-256. 778b51845e76ec9d5e9fd0357ffc511332cfd236c82eddbea6de0d61d05e59fc
- evidence_after_deploy. In an authorized canary, fill the writer places, exit the submitting CLI, free one place, and read the queued request and its single launch. Cancel a second request and prove its key becomes immediately available.

## Objective

Keep an admitted native writer request queued under pg-spawnd until capacity, cancellation, or a recorded terminal refusal resolves it.

## Decision sources

`seat_spawn.py::_open_queue` records the PID of its caller and `stall_watchdog.py::_expire_queue` treats that PID's exit as lost ownership. The Rust daemon in `serve.rs::prepare_supervisor` already owns admission and recovery for supervised work. Use its controller state and real daemon process identity. The submitted card, its resolved Keeper item keys, verified effective submitter and the existing placement check determine eligibility. Use the priority from the Keeper item records for item-bound cards (highest admitted item priority for a batch) and the existing default for itemless requests. For equal priority use persisted enqueue order. Apply the existing admission window and routing refusals. A temporary lack of writer places is waitable. A rejected card, expired deadline or unauthorized scope is terminal.

## State and ownership

Persist the private full request before acknowledging a queue record. Record its run ID, immutable request digest, admission keys, priority, enqueue order, deadline and owner generation. Publish the ordinary queued receipt with that ID. The controller daemon owns queue mutation under one lock. Reuse the dispatcher owner and native reservation generation from LE-DUPLICATE-WRITERS-FOR-ONE-BATCH, and the destination handoff from LANE-GUARD-MCP-DISPATCH. Re-anchor once their owner contract is available. Queue state extends that generation rather than creating a separate reservation or second run roster. A capacity notification and a bounded periodic rescan both wake the same worker. On daemon restart, recover or reattach durable queued work once. Record the new daemon identity before legacy readers see an adopted record. Keep the queue deadline and ID. Convert unrecoverable requests into terminal refusals with an explicit reason. Keep the reservation when the target may still own an acknowledged or indeterminate launch, until the owner reconciles it.

Under the lock, select the first eligible entry and record its launch attempt and child binding before releasing the lock. Recheck Keeper and capacity at dispatch. Preserve the queue reservation until a child owns the same keys, with the existing compare-owner transition visible to lane readers. On an unknown launch acknowledgement reconcile by the attempt ID before any retry. When cancellations race admission, the recorded transition chooses one owner: cancel a queued request immediately, or route cancellation to its acknowledged child. Release item keys on terminal refusal or cancellation in the same state transition.

## Call paths

- E1. Route validated native queue entry through the Rust daemon for CLI and MCP. In `seat_spawn.py`, delete native private-queue creation, polling, closing and second-launch branches, and keep one call to the Rust native-queue submit door before the legacy per-process wait loop. Keep the preexisting field shape at the compatibility return and ensure its early acknowledgement is a daemon receipt. Other run kinds still use their established path. A disconnected daemon gives a visible refusal before holding lanes.
- E2. Extend `serve.rs` and its tool routing with queue submit, query and cancellation. Have the drain use the existing placement and host admission runner, carrying a stable child ID and reusing the already validated native card. One attempt has one child even if the dispatcher restarts between launch and acknowledgement. Pass the attempt and child binding to the placed-host native spawn request and reconcile by that ID before retrying. A native queue row has no CLI queue owner. In the existing watchdog path remove the legacy native queue-owner handling where its call site is superseded, while leaving the generic owner and TTL handling for legacy records. On completion, show the same receipt chain through result/wait. Write the queue files and publish projections through the existing run lifecycle writer.

## Reuse

Use `overflow.py::native_launch_checks` semantics at the existing native launch boundary through its Rust equivalent, `lane_admit.rs::admit_lane` for ownership checks, and `run/supervisor.rs` for shared admission and lifecycle coordination. Keep the immediate launch path's native supervisor after admission. A queued CLI waiting for results may exit at any point without cancelling the request.

## Tests

- `native_queue_outlives_submitter_and_drains_by_priority` starts the real daemon in a scratch state with a fixture placement adapter. Saturate the writer pool, enqueue independently from short-lived processes, free slots, and assert priority then FIFO, single launches, and persistent queue receipts. Port the equivalent native queue assertions from the affected existing fixtures to Rust before deleting obsolete cases.
- `native_queue_restarts_and_does_not_duplicate_ambiguous_launch` holds a receipt after child creation, restarts the daemon and asserts recovery of the same child.
- `native_queue_terminal_records_release_keys_before_return` drives CLI and MCP cancel/refusal and races one against admission. Assert no queued ghost and that a clean subsequent request for the same key can be accepted.

## Non-goals

Queue policy for other run kinds and enabling feeder production are outside this item.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --test native_queue
```
