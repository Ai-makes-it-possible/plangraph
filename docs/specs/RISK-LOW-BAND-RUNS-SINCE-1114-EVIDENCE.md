# RISK-LOW-BAND-RUNS-SINCE-1114-EVIDENCE

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 0cb5712dc4465186ffa4822deb68ecfb558ec66cf4d62dbd3f0fac4f6fcf4c8d
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 0eada998786f4e2f82c895e021563c02b64c8ac4b41a31459879291e9b8715ba
- tree SHA-256. 727c32c40335489346a4f147f7c864687c360b4d152d38e578ea1d25f6648b23
- evidence_after_deploy. Attach only the keeper evidence reference and verified scope. No deployment needed.

## Objective

Attach a reproducible read-only inventory of rule 3.3 changes run at low risk since November 14 to the classifier item.

## Decision sources

D-6826 defines a zero-code evidence slice after RISK-RULE-33-TABLE-IN-CLASSIFIER. `src/plangraph/routing_support/risk.py:108` is the shipped `RULE_33_CLASSES` table. Use its matcher and the historical recorded band, rather than classifying the run against the current band.

## State and ownership

The routing or L1 owner reads the authorized spawner store and keeper cards, pins the snapshot and cutoff and attaches item key, run ID, matched paths, band and date. Unreadable store segments and missing historical fields prevent a completeness claim.

## Call paths

Use the recorded spawner run inventory and keeper cards. Match authorized paths using the shipped rule 3.3 patterns and normalization in `src/plangraph/routing_support/risk.py::_path_rules`, without recomputing historical bands. The routing or L1 owner attaches the scoped report as a JSON incident text on the classifier item through the existing `pg incident` door. `src/plangraph/keeper/store_cards.py::incident` writes it and `src/plangraph/keeper/store_read.py:222` returns it with `pg show --json`.

## Reuse

Use the existing parametrized fixtures in `tests/test_risk_path_classifier.py` to check shipped matching. Review the recorded-band and date filtering against four observed rows in the authorized inventory or a temporary data-only fixture containing a low match, a high match, a nonmatch and an earlier low match. No script or fixture file is committed.

## Entry points

- E1. Existing rule 3.3 classifier fixtures and scoped run inventory.
- E2. Keeper show of the classifier item.

## Tests

The card command asserts the evidence shape. The live observations in Acceptance supply the judged evidence.

## Non-goals

No classifier edits, backfilled recorded bands, code PR or write to the run store.

## Acceptance

The keeper incident text is a JSON object with marker `risk-low-band-inventory`, a nonempty scope and snapshot locator, UTC cutoff, and `runs` containing unique run IDs with item_key, run_id, date, recorded low band and a nonempty paths list. Missing readback, malformed evidence or zero matches fails the card and leaves the item open. Report zero with scope and counts and route for an explicit change of closure criteria. The classifier item's evidence must still be attachable when the operator runs the step.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Rule matches, cutoff, exclusions and run identity are reproducible. | judged E1: the historical store is external / review fixture and low-band inventory coverage / approved snapshot and counts |
| B2 | E2 | A matching attached incident has a nonempty and structurally valid run list. | judged E2: keeper host evidence requires authorized lookup / accepted incident has the marker and fields / JSON show readback |

Run the card's `check_cmd` from the repository root.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. What date boundary and run stores are authoritative? Default. Use November 14 at midnight UTC and every store in the approved fleet inventory. Option. Use the original incident window and its specifically enumerated store roots.
