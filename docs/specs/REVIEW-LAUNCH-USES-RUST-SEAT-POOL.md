# REVIEW-LAUNCH-USES-RUST-SEAT-POOL

- plan_source. Supplied sb12-1102 digest for plangraph:REVIEW-LAUNCH-USES-RUST-SEAT-POOL, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections bf748e30a9330e053c24082f16d8b57a8fe8bef01f6bb4b0c1a69ac7ca5afe9f.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 72accf1cdc7b03f5d13b981581d5c3969b1b2fb88139cf1782cefe715650e4e0
- tree SHA-256. 63076b194849199e6df197e46d60b3a48888f398305449019824d84a6366d58f
- evidence_after_deploy. No deployment evidence required. The fixture must traverse the real worker launch and finish path.

## Objective

Run review attempts in a clean, pinned Rust seat lease that survives across successive runs.

## Decision sources

The reviewed commit comes from the resolved review ref. `rust/worker-core/src/seat_pool.rs::prepare_seat` requires an actual worker slot grant of class Seat for that repository and run. The leg quota in `rust/pg-spawnd/src/seat_admission.rs::reserve_now` is a separate limit. Resolve repository and slot on the receiving host after placement. An unknown repository or absent grant produces a recorded refusal.

## State and ownership

The worker owns the lease and keeps the start proof through process-group cleanup, including failure, timeout and cancellation. Save the lifecycle proof before calling finish, then release the slot after verifying the final checkout. Dirty completion records `review_checkout_dirty`; stale callbacks cannot finish a later lease. If the group survives or reset fails, keep the slot out of supply until existing reclaim can prove it is safe. Route previews obtain no lease.

Land this item before LE-REVIEW-CARD-NO-ITEM-KEY-VERDICT-SKIPPED and LE-REVIEW-BRIEF-ITEM-CONTEXT-EMPTY-COUNTED-AS-MED. Those specs rebase their launch and registration edits onto this lease boundary. Add the documentation as a spawner-area fragment within the existing page budget.

## Call paths

- E1. Through `rust/pg-spawnd/src/runs.rs::start_prepared`, use a Rust worker launch binding for seat preparation and completion, including part and selected launches and retry on the worker. Preserve checkout isolation and permissions from `rust/pg-spawnd/src/cli_review_checkout.rs::isolate`. Cut live review callers to that binding before retiring disposable-clone launch use. The Python path cited in the item is the historical boundary. Expose the pooled lifecycle through a Rust launch verb that owns preparation, execution and finish in one invocation. A legacy caller can switch to that entry point only through the approved cutover in Q1.

## Reuse

Call the public `prepare_seat`, `finish_seat` and `verify_review_head` in `rust/worker-core/src/seat_pool.rs` and `save_lifecycle` in `rust/worker-core/src/writer_cleanup.rs`. Preserve the receiver execution proof in `docs/specs/NATIVE-REVIEW-PLACEMENT-REMOTE-SWITCH.md`. Use the public `rust/worker-core/src/slots/policy.rs::decide` through the existing locked slot-table API and the public lifecycle writer. `rust/worker-core/src/run/slot_bind.rs` documents the binding order and provides the existing supervisor configuration.

## Tests

- X1. E1, changed. cargo target review_seat_lease::review_launch_reuses_clean_repinned_seat. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_seat_lease.rs` (new). Start a real local fixture leg, dirty tracked and untracked paths, verify failure, then force reuse of a single slot at a second commit. Inspect the actual child cwd, detached head and tree status. Cover release after a refused start and prevented reuse with surviving descendants.

## Non-goals

Writer worktrees and routing policy are outside scope. Keep the group cleanup guarantees from the landed Codex cleanup change.

## Open questions

- Q1. Which rollout boundary owns direct legacy Python callers? A. Move maintained callers onto Rust review dispatch before enabling the pool. B. First complete the port of the legacy launch API and cut it over as one release. Default A, with direct legacy callers kept outside pool-enabled rollout until migrated.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A dirty attempt fails and re-leasing its slot returns a clean detached checkout at the next pinned head. | X1 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/src/review_seat_lease.rs`, `rust/pg-spawnd/tests/review_seat_lease.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
