# Reserve native writer lane keys atomically on the destination

plan_source: Keeper digest for plangraph:LANE-GUARD-MCP-DISPATCH, D-6826 and D-6852, reconciled with the current destination guard
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 73a30ab29bc1e93d9d75db23857b0c37a899c5e1d5fa1039b45e51c9f1b812d3
tree SHA-256: fa5ad7e9c90d913252f31afce62d5c8b30c5234a05467e24164b883bcd85ada8
evidence_after_deploy: Capture two simultaneous admitted-path requests to a single destination in an isolated state, the winning run or reservation and the named refusal of the other request.

## Objective

Allow only one concurrent native launch or queue registration to own a canonical item key on a destination host.

## Decision sources

The check-only guard and canonical key set already exist (`rust/pg-spawnd/src/lane_admit.rs::admit_with`, `rust/pg-spawnd/src/lane_guard.rs::launch_keys`). The destination currently checks the lanes before sandbox probing and only later publishes a record inside the native capacity lock (`src/plangraph/spawner/overflow.py::native_spawn`). Two launches can therefore both pass the same earlier check. The local queue has its own record publication path (`src/plangraph/spawner/seat_spawn.py:177–206`). Keep the shared ownership rules from LANE-GUARD-LIVE-RUN-CHECK. The current Keeper branch read owns remote branch evidence (`rust/pg-spawnd/src/lane_keeper.rs::admit`) and already audits a nonblank reason for a known branch collision. The reason never overrides a local reservation, a live run or an unreadable state. The historical branch-name substring mechanism is superseded by the exact-key Keeper projection.

D-6852 binds this parent to LANE-GUARD-STARTED-CLAIM-PHASE even though that edge was not applied to the parent. The pinned repository has no implementation or done evidence for that key and the configured Keeper read is unavailable. Before starting or landing, require an authenticated Keeper show receipt naming the exact predecessor key, done disposition and its merged/verified evidence. Re-anchor to the implementing claim-phase entry point. Preserve the current claimed-key/epoch handoff in `rust/plangraph-cli/src/feeder/workflow.rs::claim_batch` and the adopted `batch_claims` in `rust/pg-spawnd/src/native_batch_steps.rs::admit`. The reservation neither takes nor releases a Keeper claim.

## State and ownership

Use `<state>/lane-reservations/.lock` on the executing host and reuse the Rust process lock API. A private reservation binds the normalized keys, destination state, opaque owner, intended run id and time. Recover an existing journal before checking. Under the lock, refuse unreadable records first, then any live-run or reservation collision, and reserve all keys together. Staged native requests live under the reservation outside the visible runs roster until publication. Derive the owner at publish from the private destination reservation keyed by the launcher-generated run id. Validate repo and complete key set before consuming. Match the live or staged run id on compare-owner release. Ordinary failure before publication drops the reservation, and an unconverted crash reservation may expire after 120 seconds only when no owning or unreadable run record supersedes it. After successful publication the existing run record owns the keys. A later child-start failure follows the existing terminal cleanup. Keep lock order inbox, lane, lifecycle and release before network/provider IO. Preview and forwarding origins acquire no destination locks.

## Call paths

1. Fresh native launch through MCP, CLI and forwarding converges at the destination's `src/plangraph/spawner/overflow.py::native_spawn`. Keep its check-only option and Keeper preflight. Replace private request-file creation there with one call to Rust staging after the existing capacity check. Pass state and the launcher-generated request, including the draft record and validated card. Rust stages the request and reserves from the same state. The existing subsequent `self._save(record)` invokes guarded publication. Private staging must never appear to a scan as a half-created run. Recover any indicated partial promotion before admitting more requests. Return only after successful record publication and saved native request installation, before child start.
2. Preserve `src/plangraph/spawner/service.py::_save` as the caller for both initial and later publication. It retains tree and effort annotation, seat synchronization, record and environment redaction, stderr log handling, seat-artifact publication and notifications. Replace `src/plangraph/spawner/remote_ps.py::publish_run_record` with one Rust invocation that respects the configured publisher and preserves the existing ordinary, journaled and cancellation-projection behaviours. Reuse `rust/pg-spawnd/src/lifecycle_cli.rs` and `rust/worker-core/src/run/lifecycle.rs::publish`. Guard first owning native queued and running publications under the lane lock, including a queued first save with no staged request and a fresh launch with one. Reject a configured publisher that cannot perform guarded publication. Propagate the named lane refusal and clean staging on failure. The Rust publisher takes the already sanitized record body and never writes it ahead of the complete guard.
3. Consistent same-run local queue handoff belongs to LANE-GUARD-SPAWNER-NATIVE-CLI, whose checked-in spec depends on this reservation primitive. This card changes zero lines in `seat_spawn.py`. The pinned path still drops or turns the queue record into an origin receipt before `native_spawn` allocates a new run id. The successor must preserve the original local id and `started` through durable queued-to-running publication. Its queue touchpoints, with planning budgets, are `_open_queue` publication and retained owner (25 lines), `release_queue` and _writer_queue handoff (20), local recovery and direct close calls within `admit` (25), `_close_queue` terminal and cancellation paths (20), native return/refusal cleanup in `SeatSpawnMixin.spawn` (15) and `overflow.native_spawn` original id and final transition (20). For each transported block port the outcome into Rust, using sequential one-invocation port commits under D-7207. Forwarded targets retain independent tenant-local run ids. A saved resume keeps the existing run id.
4. The present card enables guarded first publication and refuses concurrent first owners. Full local queue continuity evidence is collected only after the successor wires queue transfer. Do not change `_close_queue` or claim continuity on this base.

## Reuse

Use `rust/worker-core/src/lockfile.rs::lock_for`, the worker record's atomic private writer in `rust/worker-core/src/run/record.rs::save`, `rust/pg-spawnd/src/lane_guard.rs::publish_marker` and the established typed destination validation. Preserve independent capacity, branch and local liveness evidence. Return the refusal through the existing placement error mapping.

## Tests

- `concurrent_native_mcp_and_cli_submit_only_one_owner` races the real destination paths before staging/publication on overlapping batch members. Exactly one first owner publishes, the loser gets a named lane collision and no partial ownership or started child. Disjoint keys can both start subject to capacity.
- `first_native_queue_publication_refuses_existing_reservation` drives `_open_queue` through `_save` and the new publication bridge. Assert a collision leaves no queue artifact and successful queue publication retains redaction, tree annotation and journal/record visibility. The successor owns the real same-id transition test.
- `lane_reservations_reclaim_only_unconverted_expired_owner` exercises private staging, an owner mismatch, failed journal recovery and crash expiry. Assert immediate normal-release cleanup and correct precedence for unreadable or already owned runs.

## Non-goals

Cross-host distributed locking, new branch trust, expansion of overrides and non-native adapters are outside this slice.

## Acceptance

Run the card tests after the D-6852 gate. Require one authoritative destination owner across simultaneous fresh registration and queued first publication. On deployed follow-through, capture the real local queue-to-running transition only after LANE-GUARD-SPAWNER-NATIVE-CLI lands.
