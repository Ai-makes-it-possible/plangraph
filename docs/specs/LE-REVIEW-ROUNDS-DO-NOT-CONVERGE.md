# LE-REVIEW-ROUNDS-DO-NOT-CONVERGE

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V8, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V8.
base commit: main (9b942c361cfe597f91bce5c4d73be8ab06c5d430) or the pushed FIX-ROUNDS-S1-LEDGER-HOLD-RETURN head under D-7251, with the V10 adapter applied first in this PR.
card SHA-256: aee747d88f7e031f24284029e35aae508c945e54f375e36f105b53abacc7651e
tree SHA-256: 505209991d0eaa32740216c2c9b3587f40716c148bd3a80ea98c41f7a4e478b4
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Trial evidence-grounded review rules and budgeted investigations in the existing review workflow.

## Decision sources

- Accepted plan §4 V8, §7 and R6 §§1–2 and 4–5, and plan review r1 factory-rules and V8/V10. Observe after V1. Ship with V10 in the same writer PR, starting from main after S1 lands or from the S1 pushed head under D-7251, as specified by V10. Internal application order is V10's identity, then the native timing/acceptance hunks of `e77bba9cb` from alpha for class evidence and repeated churn. Keep the existing limit and gate-equivalence behavior. Any already landed equivalent is reused. Trial result waits for V7/T2 audited outcomes. R6's scope was checked against `skills/review/SKILL.md:27–73`, `round_progress.rs::stop_reason` and the existing watchdog.
- FW-T01 requires a reproducible trigger, violated invariant and user/operational consequence with code evidence. FW-T02 requires the proposed repair to be proportional to observed harm. FW-T03 judges added tests by the incremental failure they catch. FW-T05 requires equal protection proved against existing failing cases and new replacement-path cases before a required guard may be removed; unknown equivalence leaves the guard in place. FW-T04 stays deferred. FW-T06 is U1's dispatcher epoch/revocation race. FW-T07 stays with the existing watchdog's named waiting/stalled phases.
- The existing review skill owns judgment and severity. For this trial use a private, versioned treatment receipt binding the skill digest and assigned batch. A blocked or unverified requirement remains unresolved. Nothing in this trial changes the approval validator, votes or authority.

## State and ownership

- Use the existing round owner and ledger to charge a tool or child investigation to the parent round by held run and child receipt identity. Charge duration from the recorded interval and usage from its terminal receipt exactly once, including refusal/retry. Budget refusal uses the current stop, authorized replan/escape and waiting rules. An unknown child cost is unresolved until recovered; do not zero it. V10 handles reopen generations and canonical round history. A crash leaves a pending child charge with a replay key. Dry-run evidence collects without any claim or charge. Missing treatment evidence yields an exclusion.
- The report's `--review-rules-bundle DIR` contains V10 round history, skill digest and arm assignment, investigation receipts, findings with code evidence and a blinded link to fix/escape outcome. Sources are the existing round store, raw verdict and fix records, V7 and T2 audit readback, not scraped prose for budget authority.

## Call paths and reuse

- Native pre-review, ordinary and resumed batch steps book investigative actions via the existing `native_writer_timing.rs` intervals and `round_progress.rs::admit`; watchdog continues to own wait labels. Run the existing skill lenses on normal and recovery review. `pg-spawnd health report --review-rules-bundle DIR --since RFC3339 --until RFC3339 --json` produces a replayable summary. The treatment does not change seat selection.

## Tests

- `review_rules_replay_requires_proportional_grounded_blocker` drives health replay with a reproducible harm, missing trigger, redundant proposed test and late confirmation. `required_guard_replacement_must_show_equal_protection` drives the synthetic review receipt evaluator with weakening, partial or equivalent controls and checks the owner decision in the fixture. `native_investigation_charges_parent_once_on_retry` drives actual pre-review/round admission and recovery using two children, unknown then known cost, abandoned wait, and an exhausted allowance. Base lacks the treatment replay and durable charge. Keep old verdict parsing, stop and watchdog fixtures.

## Acceptance

- Matched baseline and treatment, 14 days each, 14 post-land days for V7/T2 follow-up. Match batch size/complexity, tier, writer/reviewer family and fixed caps. Require at least 10 eligible batches per cohort, at least 15% lower median fix rounds per batch and at least 10 percentage points greater share of HIGH confirmed by a later fix. Use round admission records and adjudicated fix links. Harm is any increased confirmed escape rate per 100 landed parts from same-window V7/T2 follow-up, any unprotected removed guard or a missed critical defect. Report costs and escalations by arm. Adopt only with both gains and zero harm; drop on harm or complete no-benefit, keep existing rules on inconclusive data. Run card tests and independent bundle replay. Review skill or protected guard paths require `Gate-Edit: D-7247` when gate-managed.

## Non-goals

- Fixed caps, one-pass delta proposals, broad waste audit and active seat or approval policy remain outside the experiment.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: FIX-ROUNDS-S3-NATIVE-CODEX-IN-THE-LEDGER
