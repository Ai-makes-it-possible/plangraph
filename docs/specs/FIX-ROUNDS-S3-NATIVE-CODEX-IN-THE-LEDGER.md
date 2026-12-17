# FIX-ROUNDS-S3-NATIVE-CODEX-IN-THE-LEDGER

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, V10, §§2, 4, 7, 11 and 12; MAP2-plan-to-keeper.md, V10.
base commit: main (9b942c361cfe597f91bce5c4d73be8ab06c5d430) after FIX-ROUNDS-S1-LEDGER-HOLD-RETURN lands, or stacked on that item's pushed head under D-7251.
card SHA-256: 81e17cd05c8baa0dc7002a32c2d71ef5ba51e5b56fb2dc4bd9570dc50d12cdd6
tree SHA-256: f922865a80c6be7729be75c74b15293fcd6ba8b8128d0627c6f114f8f8802afd
evidence_after_deploy: Supply the private evidence bundle by argument, independently replay its bound inputs, and attach a scrubbed summary with data completeness and any refusals.

## Objective

Carry durable native writer round counts and child costs across every reopen while preserving the existing stops.

## Decision sources

- Accepted plan §4 V10, §7 and plan review r1 V8/V10, MAP2 S1307. Start from main once V1 and `FIX-ROUNDS-S1-LEDGER-HOLD-RETURN` have landed. If S1 remains unlanded, stack on its pushed head under D-7251, with required predecessor passes and review on the delta. S1 owns the held and terminal round record, canonical key and lock. Carry `e265d0fc7` from alpha if its native adapter is missing, then fix reopen and child charging across all native modes. The V8 companion may apply its dependent churn commit after that adapter in the same PR.
- Verified against R6 §2 and main: `native_writer_commands.rs::reopen` zeroes `review_rounds` and calls `native_writer.rs::clear_ended` with `RESUME_REOPEN_FIELDS`, currently including the blocker counts. Git/keeper-derived item or batch identity and existing numbered round records are authority, with validated run/outcome and immutable item set. Opening a new provider conversation, retrying a request or attaching a child never changes that identity. `round_progress.rs::stop_reason` retains eight, three misses and the half-initial threshold. Retain the distinct existing attended-alpha two-fix/30-minute limit and stale-base retry cap.

## State and ownership

- Hold, return or refuse a numbered slot under the existing S1 admission lock. One held round remains one round even if a process crashes before its report or resumes in a new generation. Release a refused/unstarted reservation using S1, keep started work resumable, and persist the outcome before releasing its identity. Terminal counters are reconstructed idempotently from ledger entries. Include a child cost per unique parent ledger key, round and child-attempt key, with the terminal child receipt as authority. Preserve once-only booking across retry, lost replies and duplicate completions; unresolved child charges remain pending, with explicit missing cost, until S1 readback resolves them.
- Backfill old same-run saved round evidence under the same lock only when the immutable identity, order, head, and closed or held states can be reconciled. Preserve known cumulative counters and refusal reasons; if an older record lacks reconstructable history, suspend live continuation with a named history-missing diagnostic and preserve the original record. Never silently interpret absent counters as a fresh allowance. Dry-run reads the decision and opens no record or child; refusal does not erase it.

## Call paths and reuse

- Use `native_writer_commands.rs::{resume,resume_saved,reopen}` for prompt-file, saved and supervisor stdin/socket reopen, and `native_writer.rs::{run_resume,run_recheck}` and native batch-step runner for continuing admission. Capture review, red CI, rebase and fast-check rounds through the common S1 hold/return, both on direct and recovered work. Preserve stale-head and worktree refusals with zero speculative writes. Reuse "numbered rounds" from `round_progress_history.rs`, stop decisions in `round_progress.rs` and existing scope/push/cache path owners. ENTRY E18 and E23 continue to launch review only through the existing route after the same admitted round; neither floors nor approval logic change.

## Tests

- `native_reopen_keeps_improving_and_stalled_round_histories` drives native reopen both through the production saved CLI and supervisor socket. Improving history admits its next round, stalled and eight-round histories refuse with their existing reason. Restart between attempts and include previous round, child expense, old compatible record and unreconstructable record. `native_reopen_replays_child_cost_after_lost_reply_once` drives actual round completion, concurrent reopen serialization, two child attempts and a lost acknowledgement with restart, proving one charge per child. `batch_steps_restores_round_cap_and_terminal_outcome` is the existing reload control, extended to instrument shared native child charges. Add dry-run, missing or stale ledger and authorized replan cases without reducing existing assertions.

## Acceptance

- Run both card commands. Check native restart and all named entry points, both histories and cap variants, child cost and migration/refusal cases. Replay a private bundle of scrubbed receipt references for reopened native rounds and compare running tally and final ledger cost with no resets or duplicate charges. This invariant has no statistical adoption threshold.

## Non-goals

- No new global cap, shorter cycle, alternate ledger or admission authority.

Ship with: LE-REVIEW-ROUNDS-DO-NOT-CONVERGE
