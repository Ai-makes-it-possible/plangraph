# RISK-LOW-BAND-RUNS-SINCE-1114-EVIDENCE

- plan_source. Supplied keeper contract for `plangraph:RISK-LOW-BAND-RUNS-SINCE-1114-EVIDENCE`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `458253f82cfe970f7258d4470f66c5c776e622785741c9889875dc3272545803`.
- tree SHA-256. `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy. Attach only the keeper evidence reference and verified scope. No deployment needed.

## Objective

Attach a reproducible read-only inventory of rule 3.3 changes run at low risk since November 14 to the classifier item.

## Decision sources

D-6826 defines a zero-code evidence slice after RISK-RULE-33-TABLE-IN-CLASSIFIER. `src/plangraph/routing_support/risk.py:108` is the shipped `RULE_33_CLASSES` table. Use its matcher and the historical recorded band, rather than classifying the run against the current band.

## State and ownership

The routing or L1 owner reads the authorized spawner store and keeper cards, pins the snapshot and cutoff and attaches item key, run ID, matched paths, band and date. Unreadable store segments and missing historical fields prevent a completeness claim.

## Call paths

Use the run-record read surface in `rust/pg-spawnd/src/records.rs` and current keeper card metadata. Match the path shape with the shipped table's normalization, then read evidence from the target keeper item. `src/plangraph/keeper/store.py::add_evidence` is the existing evidence owner.

## Reuse

Reuse the current risk matcher and normal keeper evidence write. No repository report or changelog change belongs to this zero-line slice.

## Tests

The acceptance observations below run against the requested evidence source.

- E1. Against a small fixture, count a matching low-band run and exclude a high-band run, a nonmatching path and a run older than the approved UTC boundary.
- B1. Compare identified runs against keeper cards and the shipped rule table. Verify deduplication of run IDs and report missing rows or unobservable path or band fields.
- X1. The authorized keeper evidence write appears on the classifier item and the readback contains the non-empty run list and the source scope.

## Non-goals

No classifier edits, backfilled recorded bands, code PR or write to the run store.

## Acceptance

Run E1 then B1 on the authorized snapshot. For X1, the card command must show a non-empty evidence list attached to the target with its scope and the listed fields. Escalate a genuinely empty result with the query scope and counts.

Run `pg-ctx context plangraph:LE-RISK-CLASSIFIER-RATES-KEEPER-API-AND-GATE-FILES-LOW`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. What date boundary and run stores are authoritative? Default. Use November 14 at midnight UTC and every store in the approved fleet inventory. Option. Use the original incident window and its specifically enumerated store roots.
