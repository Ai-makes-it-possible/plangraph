# Recognize decisions that bind an item's original premise

plan_source: Keeper digest for plangraph:KEEPER-STALE-PREMISE-PRECISION and router/DECISIONS.md rules 3.36 and 7.10
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 04428c2fbf4fac926fe885061b58471e980b211b29766e12b737599236e89083
tree SHA-256: 5f6e5dceb5b008c612034f759657b9c60691659b46359983d68587a35fa56275
evidence_after_deploy: Record context and single or batch claim outcomes for an item with a defining decision and an item with a superseding decision, plus one router reconfirm event.

## Objective

Allow the decision that defines or orders an item to coexist with its claim while keeping later premise changes visible and reconfirmable.

## Decision sources

- The reported false refusals cover D-5862, D-5858, D-5837, D-5842 and D-5853. The base already counts decision ids in an item's actual provenance and filters operational mentions such as closes and waives (`src/plangraph/keeper/store_context.py::_premise_context`, `src/plangraph/keeper/evidence_decisions.py::_build_book`). The remaining false positive is a decision row containing its own definition or order target when that row lands after the item and the item has no direct provenance reference to it.
- Reserve structured relation clauses in the trusted decision register with exact project-qualified keys, `Defines-Item: project:KEY` and `Orders-Item: project:KEY`. Keep recognized historical operational clauses. Definitions and initial orders establish provenance, while an explicit active supersession or a separate premise-changing mention keeps its current effect. Compare spans so a row can order one item and change another. Refuse malformed or ambiguous structured clauses as acknowledgements and leave the ordinary mention visible. Bare keys can still be mentioned according to the existing distinctive-key rule but cannot establish structured provenance. No inference from actor, wall clock, issue title or key substring.
- For the historical false positives lacking recorded provenance, add confirmed typed relations in the trusted decision data as an attended data correction or use `keeper reconfirm` after reading the exact binding row. The digest supplies examples to verify, with no new global list of exceptions. D-7207 applies to the parser bridge.

## State and ownership

Keeper owns the active decision index, item definition clock and reconfirm event. The cache invalidation already binds decision document changes and the event clock stamp (`src/plangraph/keeper/evidence_decisions.py::decision_book`, `src/plangraph/keeper/store_context.py::_decision_clock`). Apply the Rust index projection once per book build. Keep defining or ordering decisions in linked decisions, suppressing only their marked target mention from the newer-premise index. Preserve independent supersession and retirement fields. Discard a failed projection and surface a decision read refusal, with no empty success projection. `reconfirm` continues to require router authority, an existing decision and a nonterminal item and appends the real event under the current write transaction.

## Call paths

Replace the Python decision-book return with one invocation of `keeper-policy premise-index`, passing trusted raw decision cells and the existing result. Delete any legacy classification superseded by the Rust projection. The shared `_premise_context` keeps using the result for context, ready and claim. Exercise both `src/plangraph/keeper/store_verbs.py::claim` and `::claim_batch` through the Keeper API. A single `plangraph keeper reconfirm KEY DECISION` uses `src/plangraph/keeper/cli_verbs.py::cmd_reconfirm` and the existing API action. Rechecking after the acknowledgement must accept only through the recorded decision floor.

## Reuse

Use the existing decision row parser and operational index, numeric decision clock, exact key matching and transaction boundary. Implement only the structured relation projection in Rust. Keep force_stale and its existing audit independent of the normal path.

## Tests

- `original_order_after_definition_allows_single_and_batch_claim` drives actual context and claim verbs with a defining decision published after the definition. The same decision includes a premise-changing mention of a different key. The first key appears in linked decisions without a stale refusal. The other refuses a mixed batch atomically.
- `later_premise_change_still_requires_router_reconfirm` proves refusal on a new decision, no event from an unauthorized caller, one valid router verb and subsequent normal claim. A still later premise change refuses again. Explicit retirement remains terminal.
- `structured_order_targets_are_exact_and_fail_closed` drives the Rust decision-book action with malformed clauses, another project, a longer key and a row that explicitly supersedes an older premise. Confirm none grants a claim for the wrong target or masks supersession.

## Non-goals

No removal of the stale gate, expansion of router privileges, backdated definitions or policy change to which work is ordered.

## Acceptance

Run the card command and verify context, single claim, atomic batch refusal and reconfirm use the same decision projection. The incident replay shows the original order in provenance and proves a later conflicting decision still requires an acknowledgement.
