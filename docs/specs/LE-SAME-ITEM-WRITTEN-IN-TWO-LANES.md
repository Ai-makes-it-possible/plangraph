# LE-SAME-ITEM-WRITTEN-IN-TWO-LANES

- plan_source. Keeper item `plangraph:LE-SAME-ITEM-WRITTEN-IN-TWO-LANES` (batch p9sg digest). D-6539 is the incident source. D-7258 governs multi-item batch selection and D-7267 governs the main-branch landing model.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 17310f62e126ec6a846ffd211c2f9d4e06fbb1ca0fb3c7f5117b181ead5adb80
- tree SHA-256. f7499136298579100d8b85f8aa1302f2e64adb0a2084444eb5efcce408d0c3d9
- evidence_after_deploy. Run an authorized pair of simultaneous submissions from different launch clients for one fixture key. Capture one admitted lane and one named refusal, then verify cancelled lane cleanup and a reasoned override decision.

## Objective

Refuse a second live writer lane for the same item at dispatch and identify the lane that holds it.

## Decision sources

`lane_admit.rs::admit_with` combines the card, structured brief and inherited item keys. `lane_keeper.rs::lanes_of` reads Keeper `work_exists.lanes`. `lane_guard.rs::run_lanes` reads queued and live local records. `session/external_run.rs` has both preparation and final recheck before it registers a hand writer. Reuse those authorities, including canonical exact keys, and require verified fleet ownership or Keeper evidence for remote holders. The existing changelog fragment records the Keeper open-lane preflight already shipped on the pinned base. Append only the remaining dispatch and hand-lane behavior to that fragment. Ignore the submitting lane only when the authenticated owner presents its matching reservation, so an arbitrary claimed branch name cannot exempt a dispatch. Empty or unavailable evidence for a required source is a typed unknown result. Keep explicitly configured offline fixture support.

An override carries an authenticated operator decision or the existing authorized caller's decision reference plus a nonblank single-line reason. Record both lanes, conflicting keys, reason and authority. The existing guard may only override a verified Keeper collision. Keep the hard local safety rule against a second running owner of the same worktree, and never override an unreadable result.

## State and ownership

`lane_launch.rs::check_writer_lanes` is a check without a reservation. Serialize dispatch on the configured controller for all hosted writers. Use the dispatcher reservation generation scoped to the repository and canonical item keys as the authority, and bind it to the admitted run or hand-launch ID. Under one lock, check the whole requested key set against current reservations and the existing lane authorities, then atomically reserve the entire set before returning. Cross-host callers must reach the same controller to dispatch. Preparation or a failed spawn releases all keys, unless a queued or acknowledged running generation has taken ownership. Preserve queued ownership across CLI exit through the prerequisite daemon queue. Release it with the owner's terminal settlement after confirming no process or ambiguous child launch still holds it. Reconcile unknown remote starts by launch ID. Restart reloads the same reservation ledger and reconciles it against run and launch receipts. A dry-run uses the same checks without creating a reservation. Implementation prerequisite edges, in order. LE-DUPLICATE-WRITERS-FOR-ONE-BATCH at PR 1522 head `185eabd55fe7` defines the configured dispatcher, owner transport and repository/run ID/push-ref/key/placement reservation record. LANE-GUARD-MCP-DISPATCH at PR 1521 head `f484861ad5bd` defines destination staging and compare-owner release. Both precede LE-QUEUED-NATIVE-SPAWN-LOSES-ITS-QUEUE-OWNER in this batch. Its daemon queue implementation precedes this item, so CLI exit never releases a live queue reservation. Pin the implementation revisions in the dispatch brief and require those contracts on the implementation base before writing this item. Extend that reservation with any uncovered individual-item and attended hand-dispatch entry points. Use the same owner record and lock.

## Call paths

- E1. Keep `feeder/batch_admission.rs::check_native_duplicate` calling `pg-spawnd native-writer-policy duplicate-batch`. Extend the existing `native_writer_policy.rs` dispatch and `native_batch_admission.rs::check_card` to read the authoritative reservations alongside the existing local and Keeper evidence. That read-only door returns the canonical key and exact holder without creating a reservation. FEEDER-BRIEF-LANE-CHECK at PR 1518 head `8007969f2e78` remains the separate feeder filtering contract. Abort a requested explicit batch before publishing its brief and return lane_collision with the exact held key and holder. Retain the feeder-only filtering contract for candidate batch formation: a held seed ends the tick and a held non-seed contributes no keys, files or metadata. Invoke E2 at final dispatch to close the race after preview.
- E2. Route native card submit and final hand-launch recheck through the existing dispatcher reservation, with the shared check-only behavior from LANE-GUARD-LIVE-RUN-CHECK and the local and Keeper checks via lane_launch.rs. Bind the resulting admission to the run identity and apply the all-or-none reservation before the child becomes launchable. Use the same verb for queued and immediate launches. Renew or transfer ownership from the state change itself, and release from refusal, cancel and terminal paths.
- E3. `head_gate.rs::run` already rejects commit trailers outside the admitted brief. Drive that same gate against the admitted set produced at E2, including typed scope changes. The suite must prove unassigned keys cannot enter a normal batch via commit trailers.

## Reuse

Use existing lane sources, key parsing, keeper lookup, `lane_collision` diagnostics and head gate. Extend their shared admission call instead of adding a second duplicate-key detector. Reuse the controller and destination reservation and lifecycle transitions. This item fills the explicit-brief and hand-dispatch gaps and supplies the end-to-end regression for both native and hand lanes.

## Tests

- `batch_lane_preflight_reports_every_requested_conflict_before_rendering` drives batch admission with a Keeper-held remote key and a local writer record. Assert the key, holder and no emitted brief.
- `lane_reservation_refuses_one_of_two_hosts_and_releases_terminal_entries` drives parallel host submissions to the same fake controller and races cancel against registration. Exercise unavailable sources, permitted Keeper override with audit evidence, exact-key equality, and distinct keys that merely share a suffix.
- `lane_reservation_head_gate_rejects_trailer_outside_the_brief` constructs a commit with an unassigned `Plan-Item` and invokes the production head gate before review.

## Non-goals

Changing item classification, relaxing local checkout isolation and replacing the existing writer commit gate are outside this item.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p pg-spawnd --test lane_reservation && cargo test --manifest-path rust/Cargo.toml --locked -p plangraph-cli --test batch_lane_admission
```
