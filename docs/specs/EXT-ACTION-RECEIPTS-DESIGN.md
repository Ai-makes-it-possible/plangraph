# EXT-ACTION-RECEIPTS-DESIGN

plan_source: supplied keeper digest and the executable-model replan
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 7b297934175f580fc2c1b3aec4d2f745f0c8901a211f0295e7c7b7a0750354ed
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Attach each adopter's keeper evidence at its deployed revision where required.

## Objective

Close the external-action receipt gate when each named adopter proves its write path follows the shared model.

## Decision sources

The keeper replan moved behavior into RECEIPT-STATE-MACHINE-MODEL. `rust/pg-receipts/src/ledger.rs::begin` owns operation identity and `transition.rs::apply` owns state transitions. `docs/ext-action-receipts-adopters.md` sections 3–7 assign operations and record open design questions. D-6566 and D-6570 supply the always-on work context. D-6764 and D-6765 address rollout and wake behavior. Use adopter evidence from the current keeper definition and epoch.

## State and ownership

The gate owns its evidence checklist. Each adopter owns intent persistence, external effect, reconciliation and retry. Use durable operation identity and scope from the adopter. Unknown remains pending until authority observes the existing effect or proves the attempted effect is fenced. A repeated invocation returns its recorded disposition.

## Call paths

Read the completed model, keeper-write and seat-verdict items. Verify PR-WRITES-NO-BLIND-RESEND for PR writes, LAND-ONE-MERGE-AUTHORITY and LAND-ROLLOUT-SHADOW-CUTOVER for landing, and SPAWN-LAUNCH-RECOVERY-DESIGN, SPAWN-IDEMPOTENCY-KEY and PLACEMENT-R7B-BROKER for launch and cancel. Each row links the exact adopter evidence revision and its actual entry point. Mark missing adoption or absent proof against that adopter. Hold the gate while any required row is unresolved.

## Reuse

Use the verbs and failure cases in `rust/pg-receipts/src/ledger.rs`, `rust/pg-receipts/src/transition.rs` and `rust/pg-receipts/tests/transitions.rs`. Use `docs/ext-action-receipts-adopters.md` as the mapping, and let adopters resolve their own open design questions.

## Tests

Run the existing Rust model tests. For gate evidence require each adopter's Rust test or deployed witness that drives timeout after effect, retry with the same invocation, and definitive reconciliation before any second effect. The model tests can already pass on the base. The gate requires the independent adopter proofs as well.

## Non-goals

A second receipt design, model rewrite, new external effects and adoption code in this gate.

## Acceptance

Attach one keeper evidence row per adopter with invocation identity, intent record, unknown transition, reconciliation proof and final disposition. Put those rows in the JSON evidence attachment named by RECEIPT_ADOPTION_EVIDENCE. Each adopter entry includes the item key, exact revision, keeper epoch, proof link and pass status. Close only when the existing model suite and every row pass.
