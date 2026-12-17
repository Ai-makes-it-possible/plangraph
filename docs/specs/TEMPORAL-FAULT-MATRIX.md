# TEMPORAL-FAULT-MATRIX

- plan_source: Accepted pipeline plan v1.1, §5 F9, §§7 and 12; MAP2 F9, keeper fault matrix, R6 AR-01–06, plan §11 U1 and review r1–r4/r10.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (stack on LE-RUN-RECORD-STAYS-RUNNING-AFTER-ITS-SUPERVISOR-DIED, RUN-EXIT-NOTIFY and LE-NATIVE-PUSH-CARGO-TRIM-HANDOFF where unlanded, under D-7251; F1 orders delivery).
- card SHA-256: 8beecdcd04a73403cdfc3998886896d4b54b082c15cb76d44c37763f2da0095a
- tree SHA-256: 66c122e8963c96f6a40caf5661dec89e62e3d76405098bc278f03b419f413e85
- evidence_after_deploy: Attach the AR-01 observed matrix against the deployed SHA, then AR-02/03 receipt and generation traces plus the Temporal saved-history replay result.

## Objective

Demonstrate fenced continuation and recovery across the deployed capability matrix using the existing native and Temporal entry points.

## Decision sources

R6 AR-01–03 maps to `native_writer_commands.rs::reopen`, `batch_steps_state.rs::settle_intent`, `native_writer_push.rs::retry` and `rust/worker/tests/card_resume_restore.rs`. AR-01 must observe each in-scope single writer, batch writer/fix, Temporal worker, review and required always-on role continuation mode on the deployed binary SHA, protected policy digest and owner/supervisor identity. The deployed run result/manifest produces startup, resume, replay, quiescence and budget-retention observations with exact revision and mode. The `RecoveryCapabilityMatrixV1` input is a versioned JSON bundle of those receipts and expected producer versions, plus per-mode verdict and actionable gap. Wrong revision or unknown capability refuses AR-02/03 execution for the affected mode. A source/test inventory cannot mark a deployed cell as passing.

U1 owns the dispatcher-issued generation and result fence. Use its replay-stable resume request and generation, and U3's completion identity bound to accepted generation. Let the run owner reconcile the old execution group and Git state. An accepted distinct resume advances one generation and a duplicate returns the same saved ack. The prior worker cannot publish progress, results, review, push, merge or completion at the new generation. Use current verified check/receipt evidence over a prior free-text handoff.

## State and ownership

The dispatcher durably owns resume request ID and generation. The execution owner atomically claims that generation before start and records its acknowledgement. Disagreement or uncertain owner parks with no duplicate effect. Before snapshot require process-group teardown and no Git lock. Do not remove a lock merely to make recovery progress. Persist intent key (item/step/generation/head), read authoritative forge result after ambiguous push, and settle the matching accepted commit/effect once under the current generation. If an observed effect cannot be bound, park without issuing a second push or receipt. AR-02 includes both intent without receipt and receipt without saved row. Across a crash at these boundaries verify one claim, writer publication, review approval, push/PR, train admission and landing effect wherever the existing fixture path includes that operation. Preserve existing pending review and cumulative attempt/fix/budget ledgers on fresh context; record no new claim for a duplicate resume. Dry run reads capabilities only; error/cancel closes resources only after group exit, and a crash leaves durable intent for re-read. Use the existing run owner, leases and event namespace.

## Call paths

The continuation command checks AR-01 bundle before replaying AR-02/03, then uses native resume, placed resume, native batch replay and the Temporal card worker's actual recovery entry points. Cover E18/E23 launch and B12/B13 and D02–D04 recovery, plus D30 for Temporal merge fencing. Retry invokes the existing exact-head checks. These IDs are recovery and evidence cases. Shared approval paths continue to use existing validators without individual changes.

## Reuse

Take `ddae97100` and `e265d0fc7` where their accepted effects are missing from the writer base. The former supplies fresh resume routing, the latter the shared round ledger and its affected fixtures. Reapply the relevant hunks where needed and record shared-ledger provenance in this item's changelog fragment. Drop duplicate hunks on reconciliation. A6 owns native post-check push and U1 owns the generation issuer. Use Temporal's existing test/harness replay and add the private bundle interface to the existing Rust supervisor CLI. The older keeper criterion names a shell script. Run its ten-case contract through the Rust test target in this card.

## Tests

- `deployed_recovery_matrix_refuses_missing_or_wrong_revision` drives the CLI with legitimate and stale deployed receipts and proves AR-02/03 is blocked on unknown or unsupported cells. A missing receipt is recorded as a gap.
- `resume_fencing_survives_lost_ack_and_dispatcher_restart` drives the native/placed request twice, rejects stale generation effects, proves one resumed process, and requires a separate valid request to advance again. Verify two same-status legitimate completions have separate receipts.
- `checkpoint_requires_group_teardown_and_unlocked_git`, `post_resume_commit_uses_the_owned_worktree`, and `push_before_receipt_is_reconciled_without_repeat` drive native/batch CLI and a fixture forge. Include mismatch, ineligible push and wrong-head stamp controls.
- `fresh_context_preserves_pending_review_and_budget` drives abrupt death, provider history unavailable and a disconnect or 429 at the model-stream boundary. Resume without the old provider transcript, preserve the verified prefix and pending review, and reject a wrong prior handoff when exact check evidence disagrees. Verify cap enforcement and release.
- `temporal_faults_recover_or_end_with_one_alert` and `saved_recovery_history_replays_with_pinned_timeouts` drive the fake Temporal harness and its saved-history replay. Cover worker kill, harness kill, host loss, server/database outage, dropped completion ack, provider reset, unanswered approval, cancellation, incompatible deployment and concurrent merge contenders. Verify one alert effect, new fresh workspace for newly admitted retry, no writes/merge by stale generation, and start-to-close 100 minutes, schedule-to-close four hours, heartbeat timeout 60 seconds and cadence 10 seconds. Existing Temporal history fixtures remain valid. Main lacks the joined CLI, exact push-window and provider-history-loss cases.

## Non-goals

AR-04 waits for a machine-observable horizon and preregistered budget. AR-05's later accounting allocates item-specific attempts directly and shared overhead pro rata. AR-06 acknowledged escalation and general rescheduling are outside this first slice.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test recovery_matrix && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test native_resume_route && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test batch_steps_cli && cargo test --manifest-path rust/Cargo.toml -p pg-worker --test card_resume_restore && cargo test --manifest-path rust/Cargo.toml -p pg-worker --test replay`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

The capabilities table is the same phase-1 manifest used by F1. Extend its existing recovery entry if present.

Ship with: none (requires deployed predecessor revisions and its own fault matrix evidence)
