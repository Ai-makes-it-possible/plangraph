# RISK-LOW-BAND-RUNS-SINCE-1114-EVIDENCE

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 0cb5712dc4465186ffa4822deb68ecfb558ec66cf4d62dbd3f0fac4f6fcf4c8d
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. b4cebae19dfaea657a2c2cda7cc988c791dd4699c379a635cfa557cfe295fb2d
- tree SHA-256. 727c32c40335489346a4f147f7c864687c360b4d152d38e578ea1d25f6648b23
- evidence_after_deploy. Attach only the keeper evidence reference and verified scope. No deployment needed.

## Objective

Attach a reproducible read-only inventory of rule 3.3 changes run at low risk since November 14 to the classifier item.

## Decision sources

D-6826 defines a zero-code evidence slice after RISK-RULE-33-TABLE-IN-CLASSIFIER. `src/plangraph/routing_support/risk.py:108` is the shipped `RULE_33_CLASSES` table. Use its matcher and the historical recorded band, rather than classifying the run against the current band.

## State and ownership

Pin the approved scope, snapshot and UTC cutoff, and collect all affected low-band runs before publishing. Serialize the full run array as compact JSON and split at character boundaries. For each piece, publish an incident object with marker `risk-low-band-part`, a fresh report identifier in `report`, its one-based `part`, and the piece as a JSON string in `data`. Bound every complete serialized incident text to 1,900 characters after escaping. A long single run may span multiple parts. Publish the manifest last with marker `risk-low-band-inventory` and the same `report`, `scope`, `snapshot`, `cutoff`, `parts` and expected `total` run count. Retry an identical part safely. Use a fresh report identifier to correct a conflicting part or change the snapshot. Unreadable input leaves the report incomplete.

## Call paths

Match paths using `src/plangraph/routing_support/risk.py::_path_rules` and the recorded historical band. The routing or L1 owner attaches the inventory in bounded JSON incident texts on the classifier item using `pg incident`. `src/plangraph/keeper/store_cards.py:38` passes each text through the 2,000-character cap in `src/plangraph/keeper/store_card_values.py:99`. Read back the same incidents through `pg show --json` at `src/plangraph/keeper/store_read.py:222`.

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

Read the latest manifest on the classifier item and assemble only matching parts in exact numeric order. Collapse identical replays and fail a missing, out-of-range or conflicting part. Parse the resulting array and require the manifest's count and unique run IDs. Each row carries `item_key`, `run_id`, `date`, recorded low `band` and a nonempty `paths` list. Format cutoff and dates as UTC timestamps in the same second-resolution Z form. A missing or malformed report or zero matches fails the card and leaves the item open. Report zero with scope and counts for an explicit closure decision.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Rule matches, cutoff, exclusions and run identity are reproducible. | judged E1: the historical store is external / review fixture and low-band inventory coverage / approved snapshot and counts |
| B2 | E2 | The latest manifest and all its matching incident parts reconstruct a complete nonempty run list of the stated count. | judged E2: keeper host evidence requires authorized lookup / compare the reconstructed count and scope with the pinned query / JSON show readback |

Run the card's `check_cmd` from the repository root.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. What date boundary and run stores are authoritative? Default. Use November 14 at midnight UTC and every store in the approved fleet inventory. Option. Use the original incident window and its specifically enumerated store roots.
