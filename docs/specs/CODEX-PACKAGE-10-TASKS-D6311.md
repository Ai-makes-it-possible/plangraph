# CODEX-PACKAGE-10-TASKS-D6311

plan_source. Supplied keeper digest for `plangraph:CODEX-PACKAGE-10-TASKS-D6311` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `6eb449d797bfca3e2baad0b1cb1523fe103b4bf2ac63208f4d619bbeab0f97e4`.
tree SHA-256. `b50e08cbc6d3911c4a2a7f3321932589dc265e0548fdcc50503f79e0c92d8b51`.
evidence_after_deploy. Record one real ten-task package with writer identity, checkpoint configuration and ledger decision, tests and evaluations, reviewer IDs and delta rounds.

## Objective

Run up to ten tasks in one Codex gpt-6.2-sol writer session with in-session checks, review fixes and resumable reviewer contexts.

## Decision sources

D-6311 governs package size. The 19 November amendment keeps one writer context and assigns task selection to WORK-MODE-S4-CONSUME. The 20 November amendment preserves reviewer contexts across rounds. MERGE-TELEMETRY-LEDGER-D6311 must supply the evidence for changing checkpoint limits. Main currently hardcodes limits at `rust/pg-hook/src/checkpoint_size.rs:5` and documents them in `skills/phase-batch-orchestration/SKILL.md:42`.

## State and ownership

Bind the selected package items, single writer provider and session, approved config revision and checkpoint limit in the run evidence. Reject 11 tasks at admission. Permit successive checkpoints within one writer context, with affected tests, evaluations and fix round evidence. Keep reviewer session identity per reviewer role, family and reviewed checkpoint. Round one starts a reviewer and records its provider session ID. Later rounds resume it with the delta and outstanding findings. Start fresh only when provider evidence shows the prior context is gone or over window, and record that reason before starting. Retry evidence writes idempotently keyed to round and checkpoint.

## Call paths

Update phase-batch orchestration and its external package-worktree caller. `docs/SPAWNER.md:606` identifies that external boundary. Use `rust/pg-spawnd/src/native_batch_admission.rs::check` for placement and bind the same package validation at target registration. Native writer command `rust/pg-spawnd/src/native_writer_commands.rs::execute` and `rust/pg-spawnd/src/native_writer_review.rs:392` carry the runtime side. Read configured byte and file limits in `rust/pg-hook/src/checkpoint_size.rs::run`. The package brief includes tests, evaluations, reviewers and fixes in the writer session. Codex reviews use exec resume, Gemini uses conversation IDs and Claude retains the same subagent as the recorded reviewer.

## Reuse

Use `rust/pg-spawnd/src/native_writer_review_record.rs::record_review`, the native writer's existing resume flow and the existing checkpoint-size command and tests. Preserve family independence rules and route order.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `native_package_accepts_ten_and_refuses_eleven` | `rust/pg-spawnd/src/native_package_admission_tests.rs` | new | Drive native package admission with 10 and 11 and assert no child for the refused package. |
| B1 | `checkpoint_budget_reads_approved_limits` | `rust/pg-hook/tests/checkpoint_size.rs` | changed | Run against a fixture configuration with distinct budgets and verify committed diff boundaries and configuration evidence. |
| X1 | `package_review_round_resumes_recorded_context` | `rust/pg-spawnd/src/native_writer_review_group_tests.rs` | changed | Simulate multiple rounds, assert resume uses the same provider ID and delta, and check both recorded exceptions to fresh start. |

## Non-goals

Keep task selection with WORK-MODE-S4-CONSUME and avoid switching model or writer context within a package.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-hook --test checkpoint_size && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd native_package && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd package_review_round
```

Verify the production package-worktree caller and ledger decision before claim. Record one authorized live ten-task run before closure.

## Open questions

- Q1. What byte and file limits did the merge telemetry ledger support, and which configuration layer owns them? Options are the ledger-backed approved configuration or the currently documented limits pending evaluation. Default is retain the current operational values and hold this item's configuration change until the decision is recorded.
- Q2. Where is the external package-worktree production caller? Options are extend it in its owning tree with a Rust validator call, or move that caller into the verified native package entry by an approved migration. Default is locate the caller and add its exact path before claim.
