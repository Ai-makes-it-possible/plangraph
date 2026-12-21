# LE-REVIEW-FIX-ADMISSION-MAIN-FLOOR

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-FIX-ADMISSION-MAIN-FLOOR, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections a60e43fa12432d9132ac8e23ed6ce19c31e947ed97645e8275b6b30563727c2c.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 28b70f42f7c19736b25975f8d2abff4f121cc592051318e0d91d8fa44e20b851
- tree SHA-256. ab151eed93605b0afe95cff911061b3a7972b7ccc94346dbcb01468ef2deb286
- evidence_after_deploy. No deploy step specified.

## Objective

Bind review and fix admission to the witnessed upstream commit and refresh integration and checks when it advances.

## Decision sources

Use the C63 item contract. `rust/pg-spawnd/src/native_writer_base.rs::prepare_review_base` already records observed main, the package fork and exact candidate. Treat the witnessed upstream tip as a separate field from the package fork and the review delta base. Verify ancestry against both the original witness and freshly fetched tip. Git lookup, non-monotonic upstream and binding failures are recorded refusals.

## State and ownership

The batch run owns the immutable review packet witness, candidate and range. Re-check on each fix entry and resume before a writer turn; bind checks to both post-integration candidate and witness. Keep an advancement receipt with old and new witnesses, parent SHAs, check results and the superseded review link. Conflicts enter existing integration handling; an interrupted or unverified merge cannot authorize a fix. Repeat admission if the witness moves again before launch.

## Call paths

- E1. Bind the witness at `rust/pg-spawnd/src/native_writer_review.rs::review_run` and verify the same pin on receipt retrieval before entering `rust/pg-spawnd/src/native_batch_steps_actions.rs::fix` or the native writer flow.

- E2. When upstream advances, integrate the freshly witnessed parent, record actual parent order and rerun affected checks on the resulting exact tree. Route the new exact-head evidence through existing review policy. The recorded parent must be the witnessed upstream tip. For a hand-resolved merge require the normal integration evidence and a fresh review of any edits required by policy.

Register the new native writer fix-floor sibling module in `rust/pg-spawnd/src/native_writer_host.rs`. Put witness validation and advancement receipt handling in `rust/pg-spawnd/src/native_writer_fix_floor.rs`. Move the existing fix-admission block and the affected basis-helper implementation into that module and leave only delegation at the original entry points. Keep the already large files from growing, and keep the new module within 400 lines.

## Reuse

Use `prepare_review_base`, `rebase` and `finish_integration` in `rust/pg-spawnd/src/native_writer_base.rs` where their integration mode matches the required parent proof. Use the existing fast-check stamps and retries in `rust/pg-spawnd/src/native_batch_steps_actions.rs`. This adds fix-time proof beyond the current review-side `base_stale` retry, and does not broaden the landing policy.

## Tests

- X1. E1, changed. cargo target review_fix_floor::fix_rejects_mismatched_upstream_witness. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_fix_floor.rs` (new). Restore a saved real-Git fixture packet with an invalid witness, a divergent witness and a valid unchanged witness. Check whether the actual writer turn begins.

- X2. E2, changed. cargo target review_fix_floor::advanced_upstream_records_merge_parent_and_new_checks. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_fix_floor.rs` (new). Advance fixture upstream between review and fix, inspect the ordered parent list and exact-head check receipt. Simulate a conflict and verify no old stamp or review result alone admits the fix.

## Non-goals

Keep explicit stale-branch exceptions for seat-only review separate from fix admission and retain the existing merge queue.

## Open questions

- Q1. How should already-issued review packets without a witness recover? A. Require a fresh packet and checks if applicable. B. Recover from a uniquely bound saved admission receipt, otherwise refresh. Default B only when the receipt gives exact candidate and upstream identity.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A substituted, missing or divergent witness cannot authorize a new fix turn. | X1 |
| B2 | E2 | A moved floor produces witnessed parent integration and a fresh affected-check result before the next admission. | X2 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/tests/review_fix_floor.rs`, `rust/pg-spawnd/src/native_writer_fix_floor.rs` to `docs/native-codex-writer.md`.
