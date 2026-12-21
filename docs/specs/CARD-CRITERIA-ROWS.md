# CARD-CRITERIA-ROWS

- plan_source. Supplied keeper digest for `plangraph:CARD-CRITERIA-ROWS` in batch sb19-1102. SHA-256 of the reviewed input d93c81423e57037f689ab6a58ddc4ba16d6bdd2fbac5a023f251f7066633a60d
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 63595337234745706ac9886b86970c9b3267ab8961a7033298d5a872d44f0832
- tree SHA-256. c8f78c0d21443b04a40fa02709d1171c15d83d4a62bc8994edaccbd603a0d5d3
- evidence_after_deploy. Record one deployed legacy row, one new row with criterion evidence and a deferred check that blocks close.

## Objective

Persist checkable criterion rows and render their compact done summary while preserving legacy card reads.

## Decision sources

**Claim status: UNCLAIMABLE.** Native Keeper schema, item edit, evidence and close paths required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-5174, D-6117 and D-6329 require typed criteria under PLAN-LINT. Current done text is an item field carried by `src/plangraph/keeper/store_create.py:404` and `src/plangraph/keeper/store_read.py:209`. `src/plangraph/keeper/store_create.py:42` includes `done_criteria` in the router's active edit set. D-7207 requires an authoritative Rust transaction port before a migration or close guard can be claimed.

## State and ownership

The proposed JSON array uses exactly `id`, `text`, `check_ref`, `class`, `anti` and `stage`. IDs use uppercase C followed by a positive decimal number without leading zeroes. An ID is immutable within an item. Reordering changes array position only. Reject renumbering on save and never reuse a retired ID. `text` is nonblank. `check_ref` is `check[N]`, `check[N]::test_name`, or `heldout_check`. This spec defines `N` as a zero-based index into `smoke_checks` in saved order followed by the entire `check_cmd` as one entry. The existing card schema declares these fields at `src/plangraph/planner/card.py:35` and `src/plangraph/planner/card.py:37`. Reject an out-of-range index or a reference to a missing command. An optional `::test_name` binds the exact test selected by that entry. `heldout_check` refers to its separate field and is valid only when configured. `anti` is a JSON boolean and defaults to false if omitted on input. Proposed allowed pairs are code/code, judged/glance, judged/judge and attested/human. A set with no code row refuses `no_code_row`. The owner must confirm this matrix against PLAN-LINT before freezing the schema. Keep original free text for legacy items without criteria. For enrolled items derive `done_criteria` in saved row order with a deterministic 600-character bound. Key evidence by item, immutable criterion ID and semantic generation. Preserve the generation on reorder when text, resolved check, class, anti and stage still match. Change the generation when any of those change, including when a check-list edit changes which command `N` resolves to. An unavailable check yields `defer`, which prevents close.

## Call paths

Port the item create and edit boundary, including authenticated router edits of claimed and in-review items at `src/plangraph/keeper/store_create.py::edit_definition`, import and HTTP batch mutations. Preserve the existing epoch bump for semantic done-criteria edits at `src/plangraph/keeper/store_create.py:653`. Enroll row-backed writes through the same transaction and reject direct summary edits for enrolled rows. Require active evidence for the current item, criterion ID and check semantics at the native close boundary. The current define preview and Python storage do not provide these hooks.

- E1. Verify the prerequisite and amend the implementation packet before releasing the claim hold.

## Reuse

Use PLAN-LINT’s single Rust validator when its interface is verified. Follow production PostgreSQL migration and release tests. The existing `rust/test_support/keeper_postgres.rs:125` fixture is PostgreSQL-only. Specify a separate native local storage fixture if local support is approved; do not treat the PostgreSQL fixture as SQLite coverage.

## Tests

Executable closure tests will be bound in the activation amendment after the prerequisites land.

## Non-goals

Keep free-text legacy reads supported and keep the implementation and tests in Rust.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep the implementation unclaimable until the verified owner paths and closure checks are bound in the card and tree. | judged: prerequisite path missing or authority pending / prerequisite landed and this card amended / owner route and affected tests in the amended packet |

Run the card check from the checkout root.

```sh
if true; then printf '%s\n' 'UNCLAIMABLE - native Keeper schema, item edit, evidence and close paths required' >&2; exit 1; fi
```
The failing readiness command is intentional. The activation amendment replaces this packet's scope and check with the verified implementation and production tests. Name the real durable storage and migration files and fixture for each supported engine. Restore closure cases for exact canonical JSON and bounded render, no-code refusal, missing-check defer and close refusal, and legacy migration with an authorized active-item done-text edit and unchanged evidence IDs.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Which committed native port owns schema, item create/edit, evidence and close? Options are extend the PLAN-LINT owner transaction once it exists, or schedule a prerequisite Rust service port. Default is require the native paths and migration/deployment owner before activation.
- Q2. Does PLAN-LINT accept the proposed ID grammar and class/stage matrix? Options are use the proposed schema or adopt the dependency’s exact published schema. Default is adopt PLAN-LINT’s compatible contract and record the approved pair matrix and fixtures in the activation amendment.
