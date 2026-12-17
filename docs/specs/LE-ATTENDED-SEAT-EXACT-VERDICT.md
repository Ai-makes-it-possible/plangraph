# Attended historical review import and deferred audit

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.4 L4/T2 and §12 D-z. This replaces the draft built on the full choke-point interface and supersedes the earlier design on alpha-attended at d9a4b2159 for this split.
base commit: 1eaad4bb1ff9ed9d524e24729c76f12787fb6336
card SHA-256: 1633b2926f494c8e6645b121a0cae16c3d24a3124cbcc0afce80f20a6f10b364
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Use the archive and gate replay evidence defined by the linked landing spec.

## Objective

Deliver historical review import through [COMBINED-RANGE-REVIEW-GATE-ON-ALPHA](COMBINED-RANGE-REVIEW-GATE-ON-ALPHA.md).

## Decision sources

D-z moves L4 archive import and binding to the landing item. D-m and T2 leave the seeded audit sample and its stop rule for later. The pending sample is non-blocking for this landing.

## State and ownership

The landing item owns archive custody and replay. Later audit work owns the deterministic sample, assignments, deadlines, result dispositions and class escalation.

## Call paths

The landing item specifies the attended whole-range review and gate entry points. The deferred audit requires its own approved dispatch spec.

## Reuse

Reference the landing item's verified imported receipts and the accepted [train model](TRAIN-SELECTION-MODEL.md) for audit result arrival and disposition.

## Tests

The landing item owns import and gate regressions. Later audit work covers seeded replay without duplicate seats, all three audit answer arrival times, and the sampled-receipt stop rule.

## Non-goals

This pointer grants no implementation write set or dispatch. Audit implementation, including its non-blocking sample and stop rule, follows the landing.

## Acceptance

The landing item owns the implementation check command. This card has an empty write set until the deferred audit is specified.
