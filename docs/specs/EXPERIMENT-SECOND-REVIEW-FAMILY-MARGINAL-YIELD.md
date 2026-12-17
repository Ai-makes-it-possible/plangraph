# EXPERIMENT-SECOND-REVIEW-FAMILY-MARGINAL-YIELD

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V7, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V7.
base commit: main 9b942c361cfe597f91bce5c4d73be8ab06c5d430; named readiness and live dependencies apply.
card SHA-256: a14d5c12d307cc8fd46ec429db889b7d6be2a67d50cbd5dbab22f20cd01ed8f2
tree SHA-256: 2a8b02d3947f5d4e65e22efda52c1a78d72a7522ee369f1fd957712a2dd053ec
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Measure the marginal validated HIGH yield and cost of a second independent review family on already scheduled matched parts.

## Decision sources

- Accepted plan §4 V7, §7, D-i, D-n, D-o, D-x(5), D-z, and r1 V6/V7. Start from main. The collector can land independently. Begin observation with T2's audit/strict cohorts only after both required policies and sources exist. D-z places the full audit in post-alpha hardening. The T2 audit owner supplies seeded sample and protected part/criteria/policy metadata. V7 can consume strict/tier data from L-min once the exact current strict scope is attested, but it does not invent a normal audit stream. A matched comparison needs verified serving family; the historical planned-leg exception authorizes alpha vote import only. Exclude ambiguous actual identity from the experimental matched denominator and report it.
- M1 §7 observed no eligible controller strict pairs; M1-ws §7 observed 24 routed pairs with one later-seat unique HIGH fixed. The difference is why the new paired unit is a single exact base/head/diff/criteria/policy/part identity, not a lane or count of dispatches. Confirmed part binding is independently available through `rust/worker-core/src/review_part_acceptance.rs`, distinct from the health reports.

## State and ownership

- The attended owner freezes enrollment and preassigned order using seeded stable part identity and the two already scheduled eligible families. Blinding keeps the other answer and disposition out of the seat input; both see the same part and criteria bytes. Record intended order separately from actual timing. Dispatch belongs to T2/strict review; V7 launches zero seats and preserves required two-family votes and existing normal audit. If blinding or order cannot be proved from retained manifests, mark the record ineligible with its cause. No review count or approval path changes.
- The private schema-1 bundle is produced by the evidence collector from saved part/criteria bindings, serving records, budget receipts and adjudication. It contains hashes, assigned order, observed order, attempt and final verdict IDs, cost by attempt, blinded findings, and owner adjudication keyed by part and canonical defect, with severity, code evidence, decision and follow-up UTC. The adjudicator sees findings without family or assigned order and records accepted/rejected/ambiguous and links to fix or reproduction. Keep final adjudication and 14-day escape follow-up for each landed part. Failed attempts and unresolved pairs remain visible. Replay reads only the bundle and takes no lock, claim or launch. Reports publish aliases and aggregate numbers.

## Call paths and reuse

- Add read-only `pg-spawnd health report --review-family-bundle DIR --since RFC3339 --until RFC3339 --json` on the existing health report. Reuse typed verdict and part bindings before aggregation. Inventory ENTRY E14–E16 and E18 supplies the existing dispatch and restart provenance only; T2 owns assignment and approval. Distinguish shared validated HIGH, first family only, second family only, and ineligible findings. Count a canonical defect once. Charge all attempts for the assigned second role including retries and failed calls. Derive cost from attributable provider usage/pricing receipts, with currency and evidence version frozen. An unpriced attempt leaves the cost decision inconclusive.

## Tests

- `family_yield_deduplicates_blind_matched_parts_and_retries` drives health CLI replay of shared, unique and duplicate findings and all attempt costs. `family_yield_requires_served_families_exact_parts_and_followup` drives CLI with unknown served family, wrong diff, broken blind, wrong order, missing witness, critical escape and incomplete follow-up. Assert no evidence is delivered to any binding or gate. Base lacks the replay.

## Acceptance

- Four weeks of enrollment, then 14 days of follow-up for every enrolled landed part. Compare first-only yield to the same part with both blind answers, with preassigned order and strata by tier and pair. Require at least 30 complete eligible part pairs, at least one incremental validated HIGH per 100 parts, and second-seat cost per incremental HIGH no greater than twice first-seat cost per validated HIGH on the same pairs. Harm is one missed critical defect or an owner-confirmed escape excess above zero per 100 parts in the proposed narrower class, or a violation of T2's authorized audit/rollback bounds. Publish rates, costs, order, intervals and missing receipts. Positive evidence supports keeping the second family on that class. A complete low-yield/no-harm result can inform a separate T2 decision only with the approved loss bound, audit, minimum coverage and rollback. Harm keeps or restores two families through T2. Incomplete results retain current policy. Run card checks and independently reproduce the summary from `--review-family-bundle`.

## Non-goals

- No extra review rounds, tier reduction, vote import, closure or replacement of the T2 audit authority.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: none (starts with T2 observation and ships no round or gate change)
