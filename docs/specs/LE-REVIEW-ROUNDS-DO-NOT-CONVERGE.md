# LE-REVIEW-ROUNDS-DO-NOT-CONVERGE

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V8, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V8.
base commit: green main with FIX-ROUNDS-S2-REPLAN-PLANNER-USES-FAILURE-EVIDENCE and U1 landed, or their dependency-closed pushed head under D-7251 (planner lineage c902d37d5). Main reference 9b942c361cfe597f91bce5c4d73be8ab06c5d430. Apply V10 first in this PR.
card SHA-256: 43892a6864b0136ffb740ad83fb8a11340b01f288b3fd19743cb94079d7b8236
tree SHA-256: 7f9e6785085d15b1550c7edab9db421392531acc00bbdefdc517cce5ddd9dc0b
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Trial evidence-grounded review rules and budgeted investigations in the existing review workflow.

## Decision sources

- Accepted plan §4 V8, §7 and R6 §§1–2 and 4–5, and plan review r1 factory-rules and V8/V10. Use V10's shared S2 base and apply its identity/receipt adapter first. Apply only the class-evidence and advisory-churn hunks of `e77bba9cb`. Its `native_writer_round.rs:131–148` inserts an acting file-overlap stop before the existing convergence checks at `round_progress.rs:40–72`. Keep file overlap as report evidence and omit the extra refusal and escalation. Reuse landed equivalents. Use V1 as the telemetry baseline. Apply the report changes after V7's `health_cli.rs` changes on the shared integration path and keep both CLI verbs in the compiled entry point and use V7/T2 audited outcomes for the trial.
- FW-T01 requires a reproducible trigger, violated invariant and user/operational consequence with code evidence. FW-T02 requires the proposed repair to be proportional to observed harm. FW-T03 judges added tests by the incremental failure they catch. FW-T05 requires equal protection proved against existing failing cases and new replacement-path cases before a required guard may be removed; unknown equivalence leaves the guard in place. FW-T04 stays deferred. FW-T06 is U1's dispatcher epoch/revocation race. FW-T07 stays with the existing watchdog's named waiting/stalled phases.
- The existing review skill owns judgment and severity. For this trial use a private, versioned treatment receipt binding the skill digest and assigned batch. A blocked or unverified requirement remains unresolved. Nothing in this trial changes the approval validator, votes or authority.

## State and ownership

- V10's existing round ledger owns reservations and debits. For the treatment, reserve a bounded elapsed-ms allowance before the production native managed tool command or supervised investigation child starts. The parent budget comes from the existing authorized per-run deadline/round admission and any smaller existing child timeout. Persist that allocation before the first attempt so reopen cannot refresh it. The native session process boundary (`native_writer_session.rs:45–108`) and managed child launch (`runs.rs::start_prepared`) consume the same V10 reservation before spawn and cap command execution at its monotonic expiry. Capture native investigations that use in-process tools under their bounded parent turn and record tool results as inclusive subevents and count elapsed time once. Unsupported unbound tool execution is ineligible for treatment and cannot start managed investigation work. The native command runner and worker finalizer produce V10 schema-1 events with elapsed ms, CPU ms or typed unknown, provider usage units when known, terminal status and bound attempt identity. Budget debit uses elapsed ms. Report CPU and provider usage separately. On confirmed pre-spawn refusal release unused reservation. Otherwise retain it until valid terminal settlement. Pending charges with unverified elapsed reserve their full allocation and cannot authorize new work. Refuse exhausted allowance before launch, preserve normal stops and authorized replan, and reuse the exact child attempt IDs across recovery. Dry-run takes no reservation or charge.
- The report's `--review-rules-bundle DIR` contains V10 round history, skill digest and arm assignment, investigation receipts, findings with code evidence and a blinded link to fix/escape outcome. Sources are the existing round store, raw verdict and fix records, V7 and T2 audit readback, not scraped prose for budget authority.

## Call paths and reuse

- Native pre-review attaches the treatment's expected evidence and round identity through `pre_review.rs::prepare`. The actual tool/child launch and budget fence are the V10 native runner and shared managed launch, including resumed batch steps. `native_writer_timing.rs:38–48` books the parent turn and `round_progress.rs:235–242` keeps its blocker/round decision. The launch fence evaluates the separate investigation budget. The watchdog still owns wait labels. ENTRY E09/E11/E18/E23 keep existing launch authority, and the budget guard runs after scope ownership is known and before send. `pg-spawnd health report --review-rules-bundle DIR --since RFC3339 --until RFC3339 --json` reports retained outcomes.

## Tests

- `review_rules_replay_requires_proportional_grounded_blocker` drives health replay with reproducible harm, missing trigger, redundant proposed test and late confirmation. `required_guard_replacement_must_show_equal_protection` drives the evidence evaluator with weakening, partial or equivalent controls. `native_investigation_charges_parent_once_on_retry` drives the binary's actual managed tool process and supervised child, with pending then known costs, abandoned wait, lost reply and exhausted allowance that refuses before spawning. `declining_blockers_on_same_file_keep_existing_round_admission` drives the real native ledger with successive blocker counts falling below half while files overlap. Verify the advisory churn record and the unchanged stop decisions. Assert the new behavior is absent on the base, and retain prior verdict, cap and watchdog fixtures.

## Acceptance

- Matched baseline and treatment, 14 days each, 14 post-land days for V7/T2 follow-up. Match batch size/complexity, tier, writer/reviewer family and fixed caps. Require at least 10 eligible batches per cohort, at least 15% lower median fix rounds per batch and at least 10 percentage points greater share of HIGH confirmed by a later fix. Use round admission records and adjudicated fix links. Harm is any increased confirmed escape rate per 100 landed parts from same-window V7/T2 follow-up, any unprotected removed guard or a missed critical defect. Report costs and escalations by arm. Adopt only with both gains and zero harm; drop on harm or complete no-benefit, keep existing rules on inconclusive data. Run card tests and independent bundle replay. Review skill or protected guard paths require `Gate-Edit: D-7247` when gate-managed.

## Non-goals

- Fixed caps, one-pass delta proposals, broad waste audit and active seat or approval policy remain outside the experiment.

### Command and scope handoff

The card and tree name the allowed writer paths, including regression tests carried from listed candidates. If the accepted S1/DUP-GATES registry has not landed, hand its owner the documented command and its entry point for the single future registry. Once deployed, use the S1 schema for registration.

Ship with: FIX-ROUNDS-S3-NATIVE-CODEX-IN-THE-LEDGER
