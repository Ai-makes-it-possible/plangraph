# IN-REVIEW-ITEM-STARTS-ITS-REVIEW-REGRESSION-1

- plan_source. Operator-supplied item plangraph:IN-REVIEW-ITEM-STARTS-ITS-REVIEW-REGRESSION-1 in the spec-af-2 brief (priority 9, high review). SHA-256 12c0361c4b8e60c45e5610c038c507cd03ec7e23f01838d8b118876025887cda (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. f31111ecdbdeb9f4da928f927fbe32f97455c7f53da4e24830ae551b981ce673
- tree SHA-256. 216229f6feda68d6b4f116bf6e450f4be638c5de924a745d66211064f9da5423
- evidence_after_deploy. Read back the reported item leaving review through the program. For one day, observe zero items in review past 30 minutes without a bound review run. Land with CI green and a reader outside every writer family.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Resolve review writer provenance when possible and return unresolved items to open within 30 minutes.

## Decision sources

`rust/plangraph-cli/src/oversight/checks/item_review.rs::observe` considers a successful systemd launch a start even when the review command exits before producing a run. Its stored flag and wait policy can postpone the actual decision. `review_git.rs::writer_groups` provides commit provenance.

## State and ownership

Use the existing review resolver for the actual range and exact-head recorded writer runs. Accept only attributable provenance. Conflicting or incomplete evidence stays unresolved. Keep a launch reservation distinct from an observed run keyed by item, epoch and head. Only a bound running review or a valid verdict satisfies the review guard. At the stale boundary use the existing compare-and-return writer, preserving its head, epoch and timestamp fences. Missing writer family gets a specific reason. An unreadable census remains an explicit unknown finding. Retain the original three entry paths and deduplication.

## Call paths

- E1. `item_review.rs::observe` → `start` → existing review CLI and run record, or `review_return` for an overdue item.

## Reuse

Use `review_git.rs::writer_groups`, the run ledger and `keeper_policy/refresh_preview/python/review_return.rs`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::oversight::checks::item_review_tests::a_review_unit_without_writer_family_either_registers_or_returns_the_item. Asserts B1's result. Exercise commit and run provenance, exact-head conflicts, a successful unit invocation without a run, and the 30-minute boundary.
- X2. E1, preserved. cargo target plangraph-cli::oversight::checks::item_review_tests::every_way_into_review_starts_one_review_per_head. Asserts B2's result. Retain the three state-entry cases and same-head deduplication.

## Non-goals

Unknown provenance never permits a same-family review or a guessed family.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Resolvable provenance starts one bound review. The missing-family case returns open by the deadline with its reason. | X1 |
| B2 | E1 | All original review entry paths still start one review. | X2 |

The card's check command passes.
