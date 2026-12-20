# Reserve native writer lane keys atomically on the destination

plan_source: Keeper digest for plangraph:LANE-GUARD-MCP-DISPATCH, D-6826 and D-6852, reconciled with the current destination guard
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 539268479aced8234adfa528b3b98a21716f4c2e992373035a35dd7ac83a2bd9
tree SHA-256: b3a875aecfcfa75807b28862ffe1ec5a295dac71649a9441176715ff3f15f627
evidence_after_deploy: Capture two simultaneous admitted-path requests to a single destination in an isolated state, the winning run or reservation and the named refusal of the other request.

## Objective

Allow only one concurrent native launch or queue registration to own a canonical item key on a destination host.

## Decision sources

The check-only guard and canonical key set already exist (`rust/pg-spawnd/src/lane_admit.rs::admit_with`, `rust/pg-spawnd/src/lane_guard.rs::launch_keys`). The destination currently checks the lanes before sandbox probing and only later publishes a record inside the native capacity lock (`src/plangraph/spawner/overflow.py::native_spawn`). Two launches can therefore both pass the same earlier check. The local queue has its own record publication path (`src/plangraph/spawner/seat_spawn.py:177–206`). Keep the shared ownership rules from LANE-GUARD-LIVE-RUN-CHECK. The current Keeper branch read owns remote branch evidence (`rust/pg-spawnd/src/lane_keeper.rs::admit`) and already audits a nonblank reason for a known branch collision. The reason never overrides a local reservation, a live run or an unreadable state. The historical branch-name substring mechanism is superseded by the exact-key Keeper projection.

D-6852 binds this parent to LANE-GUARD-STARTED-CLAIM-PHASE even though that dependency was not applied to the parent at the time. Verify it is done before implementation or landing. The existing claim-phase owner retains claim state.

## State and ownership

Use `<state>/lane-reservations/.lock` on the executing host and reuse the Rust process lock API. The durable private record binds the full normalized key set, destination identity, unique owner, intended run id and creation time. Under this lock, recheck local run ownership, reject unreadable state, reject another active reservation and write one atomic all-key reservation. This gives free, reserved, run-owned and free-after-release transitions with no partially owned batch. A previously queued run transitions to live only using its saved identity and keys. Compare the owner and intended run before release. Publish the owning queued or running record and retire the reservation under the same lock. A child start failure after publication records the existing terminal outcome. Normal failure before publication drops the reservation. A crash allows reclamation after 120 seconds only when no owning or unreadable record supersedes the reservation. A matching live record is authoritative at any age. Use one resolved state for lookup, locking and publication. No holds on dry runs, previews or forwarding origins.

## Call paths

1. Keep the existing target `lane-admit` precheck on the MCP and CLI native paths. After placement and sandbox/capacity validation, `src/plangraph/spawner/overflow.py::native_spawn` calls a private Rust final registration command with the same state, guarded card, draft request and run record. The command repeats host-local admission inside the lock and publishes the authoritative key set with the requested run. Keep the current capacity-before-registration lock order, with bounded lock waits. Release the new lock before Keeper, provider or transport IO.
2. The local queue creation branch calls the same Rust publication operation. A forwarded queue origin receipt remains non-owning and never reserves. Preserve queue-to-live activation as the same owning record. Successful response is returned only after durable publication. Preserve existing native record, request-file, telemetry and audit contracts when moving the publication block to Rust. Leave later lifecycle updates on their existing path. The one-line Python bridges replace the registration behaviour and do not accept a caller-provided ownership mark.
3. Ordinary fleet session check remains check-only here. The separate native CLI adaptation may reuse the registration API when it takes ownership. Saved-run resume uses the existing supervisor's same-run restart guard and validates existing keys.

## Reuse

Use `rust/worker-core/src/lockfile.rs::lock_for`, the worker record's atomic private writer in `rust/worker-core/src/run/record.rs::save`, `rust/pg-spawnd/src/lane_guard.rs::publish_marker` and the established typed destination validation. Preserve independent capacity, branch and local liveness evidence. Return the refusal through the existing placement error mapping.

## Tests

- `concurrent_native_mcp_and_cli_submit_only_one_owner` races two real destination requests with an overlapping batch member and a fixture transport that pauses both before final registration. Exactly one registers, the loser gets a named lane collision and no partial member ownership. Repeat with distinct keys and confirm both can start subject to capacity.
- `native_queue_owns_keys_until_same_run_registers` reaches the normal local queue path and checks the durable queued owner. Exercise the handoff into running while a second request competes. The old check-only path cannot protect that interval.
- `lane_reservations_reclaim_only_unconverted_expired_owner` drives private registration with fake time, crash files, a mismatched owner and a durable run. Assert immediate cleanup on normal refusal and correct precedence for unreadable or live state.

## Non-goals

Cross-host distributed locking, new branch trust, expansion of overrides and non-native adapters are outside this slice.

## Acceptance

Run the card tests and require the cross-process barrier fixture to show one authoritative owner through publication. Verify a malformed roster still fails closed, and that restarting the installed spawner does not drop a published owner.
