# IN-REVIEW-ITEM-STARTS-ITS-REVIEW-REGRESSION-1

- plan_source. Operator-supplied item plangraph:IN-REVIEW-ITEM-STARTS-ITS-REVIEW-REGRESSION-1 in the spec-af-2 brief (priority 9, high review). SHA-256 12c0361c4b8e60c45e5610c038c507cd03ec7e23f01838d8b118876025887cda (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 820907ce011a0325cf0a70f9b25a78e9504a64900171a9fab447b654417053f6
- tree SHA-256. e6cfde2c63ef8aa73d4bcecc10b8391d92327ec4903c585e1b29f4c3ca289ae4
- evidence_after_deploy. Observe one overdue item returned by the existing Keeper action and one matching running review retained.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Return overdue review entries that have no matching reviewer run.

## Decision sources

oversight/checks/item_review.rs::observe resets since when systemd-run succeeds or a launch marker exists. A unit can exit without registering a reviewer. review_return.rs already compares epoch, update time and head before returning the item.

## State and ownership

Read the current in-review entry time from an authenticated review_entries projection next to the existing review_return route. Return each current lane key, epoch, entry sequence and entry time in one read transaction. Use the latest submitted or legacy_state_set into review for the current epoch. Store._submit records both epoch and round in submitted. store_create.py::_insert_item emits a legacy submitted without an explicit epoch immediately after its synthetic epoch-1 claim. Use that event only for the corresponding initial epoch. For a legacy item without an entry event, pin the first valid in-review updated_at for that epoch. Start markers, head discovery and later edits cannot extend that deadline.

At 30 minutes, decide returns before spending the start budget. Count a real run only if it names the same item and resolved full head, its start is at or after entry, and it is nonterminal and non-orphaned. An explicit epoch, when present, must match. Count a completed run only through existing verified review evidence for the current entry. An incomplete run census or unreadable entry timestamp yields an unknown result and retries. Keep the immediate no-head return and the tier-none close opportunity. Use the existing compare-and-return route and latest snapshot fences, so a concurrent transition wins. Keep existing launch and deduplication behavior before expiry. If a fresh start is in flight at expiry, use a fresh run census and the existing compare-and-return fence. A late run is valid only while the item retains the same in-review entry.

## Call paths

- E1. item_review.rs::observe reads current entries and the run census, drives the existing start before expiry or the existing Keeper return after expiry.

## Reuse

Register review_entries.rs from python.rs and daemon.rs. The read handler uses the same oversight authorization scope as the return check, with no WRITE_VERBS entry. Its exact docs-map target is docs/keeper-operations.md.
review_dispatch.rs::spawn_legacy_seat launches through Python, whose spawner/item_key.py has no epoch field. Use item, full head and start time for both legacy and native records, resolving the review head from the record's recorded review/diff head and then its existing head_sha fallback. Review: rejected, item-epoch and writer-run CLI flags belong to the provenance recovery item. review_args.rs currently rejects them, land/review_retry.rs constructs ReviewArgs directly, and records.rs::annotate_item does not persist them. That item must update both CLI paths and test argument validation and native annotation.

## Tests

- X1. E1, changed. cargo target plangraph-cli::oversight::checks::item_review::tests::a_spawn_without_a_review_run_cannot_extend_the_entry_deadline. Asserts B1's result. Exercise an actual entry projection and fixture starts, the 30-minute boundary, same-epoch updates, and matching native and epochless legacy runs. Reject an old run, wrong head, wrong supplied epoch or bare unit marker. Retain incomplete inputs and test compare-and-return after the item moves.
- X2. E1, preserved. cargo target plangraph-cli::oversight::checks::item_review::tests::every_way_into_review_starts_one_review_per_head. Asserts B1's result. Retain the three entry paths and same-head deduplication.

## Non-goals

Writer-family recovery from implementation ledgers and epoch-carrying dispatch follow separately.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An unregistered launch cannot hold an overdue item in review, and a matching legacy or native run can. | X1 X2 |
