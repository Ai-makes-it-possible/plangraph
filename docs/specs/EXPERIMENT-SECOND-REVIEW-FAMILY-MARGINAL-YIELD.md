# EXPERIMENT-SECOND-REVIEW-FAMILY-MARGINAL-YIELD

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V7, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V7.
base commit: the dependency-closed pushed head required by V6/T2, G5 and L4 under D-7251, or green main after their external prerequisites land. Main reference 9b942c361cfe597f91bce5c4d73be8ab06c5d430.
card SHA-256: 521502bf9024fbfe705e55cf2f776b0e91553b1e4303838870f3436526787516
tree SHA-256: f53605692405dd22c239c2dabbe746a72d3ddc34a887bcc795922570bb3ac4f9
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Measure the marginal validated HIGH yield and cost of a second independent review family on already scheduled matched parts.

## Decision sources

- Accepted plan §4 V7, §7, D-i, D-n, D-o, D-x(5), D-z and r1 V6/V7. Ship measurement with the V6/T2 roster, G5 and L4's audit work on their common base. Begin enrollment after those sources deploy. L-min and P10 supply protected tiers through T2. Strict and sampled normal pairs qualify. Require verified serving family. The historical planned-leg exception authorizes alpha vote import only. Report ambiguous serving identity separately.
- M1 §7 observed no eligible controller strict pairs; M1-ws §7 observed 24 routed pairs with one later-seat unique HIGH fixed. The difference is why the new paired unit is a single exact base/head/diff/criteria/policy/part identity, not a lane or count of dispatches. Confirmed part binding is independently available through `rust/worker-core/src/review_part_acceptance.rs`, distinct from the health reports.

## State and ownership

- Before either carrier is sent, G0a's protected roster and T2's G2b transaction persist the schema-1 blind binding for new strict and selected normal scopes. Bind campaign and cohort, exact repository/base/head/diff/criteria/policy/scope digests, primary/optional or required slot IDs, two outside families, seeded stable order, both payload digests and identical admissible evidence digest. Keep first/second analysis order separate from actual send time and required/optional seat status. Scope, criteria and evidence must match. Omit the other answer and audit status from both payloads. The actual send owner records slot, generation, run ID and attempt for each retry. The read-only collector joins these protected rows.
- The schema-1 private bundle includes protected roster and launch bindings, serving witnesses from G1, terminal usage, attended frozen price table and outcome/disposition rows, plus a hash manifest. At terminal capture the existing worker completion owner (`run/finalize.rs::finish`) exports typed per-provider-call usage from the harness attempt evidence: slot/generation/run/attempt, provider call ID, served provider/model/family, billed units including input/cached input/output tokens or other separately priced unit, and source digest. Bill actual calls including failures and retries. A no-call refusal is zero only with a positive no-call witness. The attended experiment owner pins a schema-1 table before enrollment with revision, currency, provider/model, usage unit, effective interval and integer price per stated unit. Bind its digest to the campaign and resolve exactly one row per applicable call/unit. An unpriced or absent attempt remains missing. Reject duplicate launch, usage or rate join keys, conflicting scope or serving witness and reordered or unblinded payloads. Keep excluded pairs and reason counts. The adjudicator sees findings without family or assigned order and records a canonical defect ID, severity, code evidence, decision and follow-up UTC timestamp, including 14-day escape follow-up. Replay reads only the bundle and takes no lock, claim or launch. Publish aggregate numbers and aliases.

## Call paths and reuse

- Extend the existing reporter with `pg-spawnd health report --review-family-bundle DIR --since RFC3339 --until RFC3339 --json`. `review_part_plan.rs:37–43` supplies scope identity, while the saved attempt at `review_part_executor.rs:39–46` covers dispatch only. Use the protected pre-send and terminal events above for order, blindness and cost. ENTRY E14–E16 and E18 reuse the T2/G0a roster and shared recovery owner. No additional entry point assigns or counts votes. Deduplicate canonical defects into shared, first-only and second-only and charge all calls to their preassigned role. Report missing eligibility, pricing and follow-up separately.

## Tests

- `family_yield_deduplicates_blind_matched_parts_and_retries` drives health CLI replay of shared, unique and duplicate findings and all actual attempt costs. `family_yield_requires_served_families_exact_parts_and_followup` drives unknown family, wrong diff, missing/duplicate join, broken blind, wrong order, critical escape and incomplete follow-up. `family_yield_handles_zero_high_zero_cost_and_unpriced_retries` drives CLI first-only, second-only, neither, verified zero-price calls, positive-priced second work versus zero-priced first work and an unpriced retry. Assert the exact rates, null denominators and adoption status. The combined PR's roster fixture checks pre-send persistence and omits peer contents. The new report assertions fail on the base.

## Acceptance

- Enroll four weeks, then allow 14 days of follow-up for every enrolled landed part. Compare first-only yield to the same part with both blind answers, stratified by protected tier and pair. Require 30 complete eligible part pairs and at least one incremental validated HIGH per 100 parts. Use distinct first-seat validated HIGHs (including shared) for first-seat cost per HIGH and distinct second-only validated HIGHs for incremental cost per HIGH. A zero finding denominator yields null cost per HIGH and its typed reason. If only the second seat finds HIGHs, publish the positive marginal yield and second-seat cost with a cost comparison marked inconclusive. First-only or neither fails the marginal yield threshold on complete data. When both finding denominators are positive, compare costs directly: priced zero for both passes the cost bound, positive second cost against zero first cost fails it, and zero second cost against positive first cost passes it. Missing pricing or usage makes the cost decision inconclusive even with measurable findings. Require second cost per incremental HIGH no greater than twice first cost per HIGH. Harm is one missed critical defect, any owner-confirmed escape excess per 100 parts in the proposed narrower class, or violation of T2's authorized audit/rollback bounds. Publish rates, costs, order, intervals and missing receipts. Positive evidence supports keeping the second family on that class. A complete low-yield/no-harm result can inform a separate T2 decision only with the approved loss bound, audit, minimum coverage and rollback. Harm keeps or restores two families through T2. Incomplete results retain current policy. Run card checks and independently reproduce the summary from `--review-family-bundle`.

## Non-goals

- No extra review rounds, tier reduction, vote import, closure or replacement of the T2 audit authority.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: LE-RISK-CLASSIFIER-RATES-KEEPER-API-AND-GATE-FILES-LOW, LE-ATTENDED-SEAT-EXACT-VERDICT, REVIEW-ROUTE-FALLS-BACK-ACROSS-PROVIDERS-BY-OWNER-MAP
