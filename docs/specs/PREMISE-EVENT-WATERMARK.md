# PREMISE-EVENT-WATERMARK

plan_source: supplied keeper digest for plangraph:PREMISE-EVENT-WATERMARK and the deployed premise event and reconfirmation contracts
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 6ba4006c92f27f2b1120591f669c18fb2d8ad35e62c263953e0c5fa842268abc
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Attach a read-only context sample and fixture replay showing unchanged anchors after metadata-only edits and rehome.

## Objective

Verify that Keeper advances its shared decision watermark only on recorded premise changes and preserves an item's own anchor through metadata edits.

## Decision sources

D-6826 and the named Keeper premise decisions apply to the landed slice at `src/plangraph/keeper/store_context.py::_ClockReader`. `src/plangraph/keeper/item_fields.py:111` supplies the four-field audit allowlist. The current audited reconfirmation contract in `docs/KEEPER.md:542` and `_ClockReader::read` adds an item-local floor and distinguishes a structured creation `premise_note` from historical operational notes. Preserve this later behavior on the pinned base.

## State and ownership

Replay decoded events by sequence and checkpoint the running maximum only from trusted paths. At creation take the recorded description and structured authored premise note. For edits take changed after strings from the four-field audit pair, actual recorded top-level description changes and the matching criteria amendment ledger row when the edit pair lacks it. Exclude before values, unchanged fields, fields-only mentions, migrated note text, arbitrary metadata and carried rehome data. Rehome copies the original anchor and local confirmation evidence. A later confirmed local floor applies only to its own item. An uncited item uses the running mark at its own last actual premise event, with absence represented as unknown.

## Call paths

`ContextMixin::_decision_clock` feeds `_watermark` and `_premise_context`. Use that path from the task context, agent-ready and claim preflight. Review `store_create.py:425` for the emitted event shape. Use only persisted payload and ledger data in a replay fixture, including historical rows that have no audit pair.

## Reuse

Reuse the landed `CLOCK_PREMISE_FIELDS`, `_ClockReader` and task-context guard tests. The existing Python remains frozen by D-7207. This item carries a verification scope because the event clock and exclusion behavior are already on the base.

## Tests

Run the existing task-context guard cases for definition metadata, ledger-only criteria, metadata edits, rehome, historical notes, structured authored creation notes, and isolated local reconfirmation. Confirm the tested entry points agree on the replayed floor. These existing tests are baseline evidence and require no Python edits.

## Non-goals

Introducing new premise evidence fields, changing policy for direct citations, and duplicating the clock for claims.

## Acceptance

Run `PYTHONPATH=src python3 -m pytest -q tests/test_task_context_guard.py` against the base contract and attach the deployed-version context readback. Close when the replay and live readback identify the same event-driven boundary.
