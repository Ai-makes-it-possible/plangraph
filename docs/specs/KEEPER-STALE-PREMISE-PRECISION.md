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

Keeper owns the active decision index, item definition clock and reconfirm event. The cache already invalidates on a decision document change and the event clock stamp (`src/plangraph/keeper/evidence_decisions.py::decision_book`, `src/plangraph/keeper/store_context.py::_decision_clock`). Apply the Rust projection once per book build. Keep defining and ordering decisions in linked decisions and suppress only their marked target spans from newer-premise detection. Preserve supersession and retirement. A malformed, incomplete or ambiguous Defines-Item or Orders-Item clause supplies no provenance. Leave its ordinary mentions visible and continue building the book. IO, command or response-schema failure instead yields DecisionsUnreadable and never caches an empty success. Existing router reconfirm authority, nonterminal-state check and event transaction remain as in `store_context.py::reconfirm`.

## Call paths

Replace the implementation of `src/plangraph/keeper/evidence_decisions.py::_build_book` with one Rust invocation line. Python retains `_decision_cell` as the sole Markdown row-to-cell extractor and keeps the existing `superseded_map` parser. Send JSON `{version:1,cells:[{decision_id,cell}],superseded:{old:new}}`, with one cell per trusted row line in input order. Rust owns all token and relation spans used by the book projection. It ports the operational-list, retirement and unchanged-premise filtering from the removed loop, then applies the new exact-key clauses against those same spans. Match the pinned existing token boundaries. Rust returns `{version:1,index:{key:[decision_id]},premise_index:{key:[decision_id]},retired_items:{key:decision_id}}`. Deduplicate and order decision arrays numerically. The bridge combines those fields with the original Python `rows` and `superseded` map. Do not transmit raw Markdown rows or independently retokenize cells after projection.

The shared `store_context.py::_premise_context` uses the result for context, ready and claim. The entry points `src/plangraph/keeper/store_verbs.py::claim` and `::claim_batch` apply the same refusal. `_commit_lease_batch` returns ordered per-key results from one transaction and persists successful keys alongside refused keys. A single `plangraph keeper reconfirm KEY DECISION` uses `src/plangraph/keeper/cli_verbs.py::cmd_reconfirm` and the existing API action. Rechecking after the acknowledgement uses only the recorded decision floor.

## Reuse

Preserve Python's existing decision-cell extraction and decision supersession parser. Port the index loop so Rust alone computes token spans for that projection. Reuse the numeric decision clock, exact-key semantics, per-key batch results and transaction boundary. Keep force_stale and its existing audit independent of the normal path.

## Tests

- `original_order_after_definition_allows_single_and_batch_claim` drives actual context and claim verbs with a defining decision published after the definition. The same decision includes a premise-changing mention of a different key. Use separate single-claim and mixed-batch setups. The first key appears in linked decisions, returns a normal claim and remains claimed after the mixed batch. The other gets its own `error` and `msg` and remains unclaimed. Verify the batch results in request order and both audit outcomes.
- `later_premise_change_still_requires_router_reconfirm` proves refusal on a new decision, no event from an unauthorized caller, one valid router verb and subsequent normal claim. A still later premise change refuses again. Explicit retirement remains terminal.
- `structured_order_targets_are_exact_and_fail_closed` drives the Rust decision-book action with malformed clauses, another project, a longer key, repeated mentions and a row that explicitly supersedes an older premise. A malformed relation leaves its ordinary premise mention visible, including when the same document has valid clauses for other keys.

## Non-goals

No removal of the stale gate, expansion of router privileges, backdated definitions or policy change to which work is ordered.

## Acceptance

Run the card command and verify that context, single claim, mixed batch per-key results and reconfirm use the same decision projection. The incident replay shows the original order in provenance and proves a later conflicting decision still requires acknowledgement.
