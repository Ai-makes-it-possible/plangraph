# FIX-ROUNDS-S3-NATIVE-CODEX-IN-THE-LEDGER

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V10, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V10.
base commit: green main with FIX-ROUNDS-S2-REPLAN-PLANNER-USES-FAILURE-EVIDENCE and U1 landed, or their dependency-closed pushed head under D-7251 (planner lineage c902d37d5). Main reference 9b942c361cfe597f91bce5c4d73be8ab06c5d430.
card SHA-256: be21f4c0245ab87b9d2938204f9afdd6321701696fc47912a668c2bcbb93d203
tree SHA-256: cfa503bfbd8ab5aa2c4238d2d9746196390ac7643add11452853679bdc625d10
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Carry durable native writer round counts and child costs across every reopen while preserving the existing stops.

## Decision sources

- Accepted plan §4 V10, §7 and plan review r1 V8/V10, MAP2 S1307. S1 (`FIX-ROUNDS-S1-LEDGER-HOLD-RETURN`) is present on main and owns the canonical key, held/terminal record and lock (`round_progress_history.rs:20–69`). Require `FIX-ROUNDS-S2-REPLAN-PLANNER-USES-FAILURE-EVIDENCE` from main or its pushed, dependency-closed head containing the planner of `c902d37d5`. Main's `round_replan.rs:13` has no such planner module. Carry the native adapter from `e265d0fc7` onto that real base after verifying equivalent S2 interfaces and keeping its tests. For an unlanded S2 require both passes and a review of this group's delta under D-7251. Before seating require U1's dispatcher-owned generation and host lookup on the dependency-closed base. V1 measurements must be ready before evidence collection. Implement V10's adapter and receipt protocol before V8 in the same PR. V8 integrates the report after V7's health CLI is present.
- Verified against R6 §2 and main: `native_writer_commands.rs::reopen` zeroes `review_rounds` and calls `native_writer.rs::clear_ended` with `RESUME_REOPEN_FIELDS`, currently including the blocker counts. Git/keeper-derived item or batch identity and existing numbered round records are authority, with validated run/outcome and immutable item set. Opening a new provider conversation, retrying a request or attaching a child never changes that identity. `round_progress.rs::stop_reason` retains eight, three misses and the half-initial threshold. Retain the distinct existing attended-alpha two-fix/30-minute limit and stale-base retry cap.

## State and ownership

- Hold, return or refuse a numbered slot under S1's existing lock. A held round stays one round across retries and generations. Return an unstarted reservation using S1, keep started work resumable, and persist the outcome before releasing its identity. Reconstruct terminal counters idempotently. Keep previously persisted round caps and budget state.
- The V10 native round owner reserves each investigation before execution under the same ledger lock. For tool execution the native managed command runner emits the terminal receipt at process exit. For a supervised child `rust/worker-core/src/run/finalize.rs::finish` writes it to the child's canonical terminal run record before releasing ownership. The schema-1 reservation and terminal receipt share exact parent batch/ledger key, numbered round, parent run/generation, logical investigation ID, child or tool run/attempt ID, owning execution host and command/intent digest. Store typed outcome, monotonic elapsed ms, attributable process-group CPU ms or null and provider usage counters with units where available. UTC bounds are for audit. Use the runner's authoritative started/terminal records. A verified refusal before execution records zero elapsed, and missing evidence remains pending. Persist each terminal debit exactly once by full attempt key. Recovery uses the durable reservation and U1's dispatcher-owned execution-host/generation lookup to read that exact child record, never a scanner's host or an arbitrary caller receipt. Replays of the same proof leave the total unchanged. Conflicting or stale-generation receipts refuse. Accept a late equivalent terminal proof for the reserved historical generation once, retaining its original debit owner. Pending charges and exhausted state survive reopen.
- Backfill old same-run saved round evidence under the same lock only when the immutable identity, order, head, and closed or held states can be reconciled. Preserve known cumulative counters and refusal reasons; if an older record lacks reconstructable history, suspend live continuation with a named history-missing diagnostic and preserve the original record. Never silently interpret absent counters as a fresh allowance. Dry-run reads the decision and opens no record or child; refusal does not erase it.

## Call paths and reuse

- Use `native_writer_commands.rs::{resume,resume_saved,reopen}` for prompt-file, saved and supervisor stdin/socket reopen, and `native_writer.rs::{run_resume,run_recheck}` and the native batch-step runner for continuing admission. Capture review, red CI, rebase and fast-check rounds through S1 hold/return. Extend `native_writer_remote_resume.rs::check` at line 76 for the existing generation acknowledgment and preserve lost-reply idempotence. Reconcile pending investigations by their saved receipt locator before admitting newer work under the same ledger. Reuse numbered rounds from `round_progress_history.rs`, stop decisions in `round_progress.rs`, and the existing scope/push/cache owners. ENTRY E18 and E23 reach existing review launch only after round admission.

## Tests

- `native_reopen_keeps_improving_and_stalled_round_histories` drives saved native reopen and the production supervisor socket with improving, stalled and eight-round histories, migration and restart. `native_reopen_replays_child_cost_after_lost_reply_once` drives two actual child attempts and a lost acknowledgment with restart, asserting pending unknown cost, duplicate and late receipt handling, stale/conflicting receipt refusal and the persisted total across concurrent reopen. `supervisor_reopen_keeps_round_identity_and_child_cost` executes the existing binary supervisor harness and exercises the generation acknowledgment. `child_terminal_receipt_binds_parent_attempt_before_release` drives the worker finalizer. Retain the distinct `batch_steps_restores_round_cap_and_terminal_outcome` CLI reload control with shared child costs. Exercise refusals, authorized replan and dry run while retaining existing assertions. The new bindings and persistence checks fail on main.

## Acceptance

- Run the card checks, including positive listings and execution for both binary slices and the separate batch-steps CLI test target. Run the independent lost-reply case from the held-out command. Check native restart and all named entry points, both histories and cap variants, child cost and migration/refusal cases. Replay a private bundle of scrubbed receipt references for reopened native rounds and compare running tally and final ledger cost with no resets or duplicate charges. This invariant has no statistical adoption threshold.

## Non-goals

- No new global cap, shorter cycle, alternate ledger or admission authority.

Ship with: LE-REVIEW-ROUNDS-DO-NOT-CONVERGE
