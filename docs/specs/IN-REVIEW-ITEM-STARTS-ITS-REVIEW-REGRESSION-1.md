# IN-REVIEW-ITEM-STARTS-ITS-REVIEW-REGRESSION-1

- plan_source. Operator-supplied item plangraph:IN-REVIEW-ITEM-STARTS-ITS-REVIEW-REGRESSION-1 in the spec-af-2 brief (priority 9, high review). SHA-256 12c0361c4b8e60c45e5610c038c507cd03ec7e23f01838d8b118876025887cda (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 8d715e64178e8319cea5192c45459dfb91186e157135b63b712972d57928b48b
- tree SHA-256. e4e63643346a7b19620b84c4629cc3ff2f9c4930ea8d030cb961213984d93881
- evidence_after_deploy. Read back the reported item leaving review through the program. For one day, observe zero items in review past 30 minutes without a bound review run. Land with CI green and a reader outside every writer family.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Resolve review writer provenance when possible and return unresolved items to open within 30 minutes.

## Decision sources

`rust/plangraph-cli/src/oversight/checks/item_review.rs::observe` considers a successful systemd launch a start even when the review command exits before producing a run. Its stored flag and wait policy can postpone the actual decision. `review_git.rs::writer_groups` provides commit provenance.

## State and ownership

Use the actual full base and head for writer-family lookup. In `item_review.rs::start`, use the existing Probe for Git and run discovery and an injectable writer lookup that returns the same result type as `review_git::writer_groups`. Prefer commit-level provenance. A local implementation run can supply missing families only if its ledger binds this item, epoch, full base and full final head, and its served model resolves through the existing family registry. Conflicting or incomplete records leave the family unresolved. Pass the current epoch as `--item-epoch N` and only the candidate run ID as `--writer-run ID` to the bound review CLI. The review command reloads and revalidates it for the same item and exact range before supplying missing family exclusions. Preserve known per-commit families, validate the union across the range, and carry the single-item epoch in the review card, through `pg-spawnd/src/records.rs::annotate_item` into the initial review record, and into the verdict’s existing run binding.

Measure 30 minutes from the current entry into in_review. Expose one authenticated read projection `review_entries` from `review_return.rs` for the oversight run. Join in-review items and their latest entry event under Keeper’s read transaction, returning key, epoch, entry time and entry sequence only. Count the latest `submitted`, imported in-review definition, or `legacy_state_set` transition into review, using the current epoch. The global `events` page has no item filter and is unsuitable for a bounded oversight pass. For baseline rows without transition history, pin the first valid in-review `updated_at` in the checkpoint for that epoch. Later edits, head discovery, launch attempts and observed completion cannot reset the entry time. A systemd launch only reserves a seat. Registration means a nonterminal, non-orphaned reviewer run bound to this item, epoch and full head in the run ledger. A completed run satisfies the guard only with a valid verdict for that binding. A stale launch, unrelated or unbound run, and a mismatched verdict do not qualify. After the deadline prioritize returns over new launches and use the existing compare-and-return route with the latest snapshot's timestamp, epoch and head fences. Report a specific missing-family reason when known. Preserve the existing immediate no-evidence return and tier-none close opportunity. An unreadable run census or transition history produces an explicit unknown finding. Retain the deadline and retry. Keep the original three entry paths and same-head deduplication.

## Call paths

- E1. `item_review.rs::observe` → `start` → existing review CLI and run record, or `review_return` for an overdue item.

## Reuse

Use `review_git.rs::writer_groups`, the run ledger and `keeper_policy/refresh_preview/python/review_return.rs`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::oversight::checks::item_review::tests::a_review_unit_without_writer_family_either_registers_or_returns_the_item. Asserts B1's result. Stub writer lookup and run discovery through Probe or the injected lookup, without external Git or Python. Exercise commit and run provenance, exact-head conflicts, a successful unit invocation without a run, and the 30-minute boundary. Assert a delayed launch never buys another 30 minutes and only a correctly bound running record or valid verdict qualifies.
- X2. E1, preserved. cargo target plangraph-cli::oversight::checks::item_review::tests::every_way_into_review_starts_one_review_per_head. Asserts B2's result. Retain the three state-entry cases and same-head deduplication.

## Non-goals

Unknown provenance never permits a same-family review or a guessed family.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Resolvable provenance starts one bound review. The missing-family case returns open by the deadline with its reason. | X1 |
| B2 | E1 | All original review entry paths still start one review. | X2 |

The card's check command passes.
