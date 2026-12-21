# CODEX-PACKAGE-10-TASKS-D6311

- plan_source. Supplied keeper digest for `plangraph:CODEX-PACKAGE-10-TASKS-D6311` in batch sb19-1102. SHA-256 of the reviewed input 4945818b7acacc176f6004832aca44789310fdfd36fac231393f3484127acd64
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. ec9db5336eb1f75a3af4665e1f804177ae968e94e4c66745c038f60102543192
- tree SHA-256. 45581a8671fa061b3bf0e80f513d701bf9ad3a03e244171378aaf0114ddbd3c3
- evidence_after_deploy. Record one real ten-task package with writer identity, checkpoint configuration and ledger decision, tests and evaluations, reviewer IDs and delta rounds.

## Objective

Run up to ten tasks in one Codex gpt-6.2-sol writer session with in-session checks, review fixes and resumable reviewer contexts.

## Decision sources

**Claim status: UNCLAIMABLE.** Review continuation, checkpoint ledger decision and package-worktree caller required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-6311 governs package size. The 19 November amendment keeps one writer context and assigns task selection to WORK-MODE-S4-CONSUME. The 20 November amendment preserves reviewer contexts across rounds. MERGE-TELEMETRY-LEDGER-D6311 must supply the evidence for changing checkpoint limits. Main currently hardcodes limits at `rust/pg-hook/src/checkpoint_size.rs::MAX_BYTES` and `rust/pg-hook/src/checkpoint_size.rs::MAX_FILES` and documents them in `skills/phase-batch-orchestration/SKILL.md:42`. LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION is a required predecessor and owns per-seat identity, resume, restart rules and verdict binding.

## State and ownership

Keep a single writer provider, writer session and ten-item admitted roster for the full package. Record package identity, evidence/checkpoint configuration and each round’s existing review run reference. The review continuation owner retains all provider session IDs and round delta/restart decisions. The package stores references to matched review receipts and records test/evaluation and fix-round evidence. Refuse 11 items before placement or child launch.

## Call paths

Use `rust/pg-spawnd/src/native_batch_admission.rs::check` for placement and apply the same count check in native target registration. D-6311’s external package-worktree boundary is documented at `docs/SPAWNER.md:606`. Point the package to the LE continuation entry with the previous review run ID and current checkpoint, and identify the external production caller before activation. Apply the approved configuration to `rust/pg-hook/src/checkpoint_size.rs::run`.

- E1. Exercise `native_package_accepts_ten_and_refuses_eleven` at its entry point described below.
- E2. Exercise `checkpoint_budget_reads_approved_limits` at its entry point described below.
- E3. Exercise `native_package_records_shared_continuation_receipts` at its entry point described below.

## Reuse

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Reuse the LE spec’s planned shared `review_continuation` and `run::review_session` owner interfaces after they land. Record a reference to the admitted review receipt and delta evidence with the package round. Avoid a package-owned reviewer session store or provider resume builder.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target pg-spawnd::native_package_admission_tests::native_package_accepts_ten_and_refuses_eleven. Asserts B1's outcome. `rust/pg-spawnd/src/native_package_admission_tests.rs` (new test, new file).
- X2. E2, changed. cargo target checkpoint_size::checkpoint_budget_reads_approved_limits. Asserts B2's outcome. `rust/pg-hook/tests/checkpoint_size.rs` (new test, changed file).
- X3. E3, changed. cargo target pg-spawnd::native_package_admission_tests::native_package_records_shared_continuation_receipts. Asserts B3's outcome. `rust/pg-spawnd/src/native_package_admission_tests.rs` (new test, new file).

## Non-goals

Keep `docs/SPAWNER.md` at or below its pinned 667 lines through an in-place pointer. Put the details in the other scoped guides. The lane size gate reserves 60 lines from the 728-line cap (`tools/check_file_size.py:55` and `tools/check_file_size.py:56`).

Keep task selection with WORK-MODE-S4-CONSUME and avoid switching model or writer context within a package.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive native package admission with 10 and 11 and assert no child for the refused package. | X1 |
| B2 | E2 | Run against a fixture configuration with distinct budgets and verify committed diff boundaries and configuration evidence. | X2 |
| B3 | E3 | Across two package checkpoints observe the real shared continuation call and receipt link. Verify package evidence reads the same provider identity from its receipt, with any fresh-seat reason recorded by the shared owner. | X3 |

Run the card check from the checkout root.

```sh
# X1 native_package_accepts_ten_and_refuses_eleven
# X2 checkpoint_budget_reads_approved_limits
# X3 native_package_records_shared_continuation_receipts
if true; then printf '%s\n' 'UNCLAIMABLE - review continuation, checkpoint ledger decision and package-worktree caller required' >&2; exit 1; fi
```

The activation check must run each named executable case with its exact target and test filter and require a passing result for each X row before release.
When the prerequisites are verified, run cargo test --locked --manifest-path rust/Cargo.toml -p pg-hook --test checkpoint_size and cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd native_package. Before closure record an authorized real ten-task run.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. What byte and file limits did the merge telemetry ledger support, and which configuration layer owns them? Options are the ledger-backed approved configuration or the currently documented limits pending evaluation. Default is retain the current operational values and hold this item's configuration change until the decision is recorded.
- Q2. Where is the external package-worktree production caller? Options are extend it in its owning tree with a Rust validator call, or move that caller into the verified native package entry by an approved migration. Default is locate the caller and add its exact path before claim.
