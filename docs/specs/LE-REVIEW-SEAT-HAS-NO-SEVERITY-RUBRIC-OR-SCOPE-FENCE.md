# LE-REVIEW-SEAT-HAS-NO-SEVERITY-RUBRIC-OR-SCOPE-FENCE

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-SEAT-HAS-NO-SEVERITY-RUBRIC-OR-SCOPE-FENCE, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections cbf4f542ecdfe4cc4037376496762a0274ab548979b6d33fab8620bb5ad167cd.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 283b70d911c32747479ddcfb6d81fca7e5cc9607efdf0061dba264f7b0b4acbc
- tree SHA-256. c78c3676c54ec57e0239f09693f881e38401e763f7ea82b40067958a613dcdd7
- evidence_after_deploy. On a real admitted head, quote one successful Cargo test and one successful pytest from the same seat. Report that cohort’s size, acceptance rate and rounds against the incident cohort.

## Objective

Give native reviewers the item rubric, current review scope and usable test evidence.

## Decision sources

D-6879 and D-6885 are cited by the item. Use the existing `skills/review/SKILL.md` severity and scope rules. Routine failure, data loss and a test unable to catch the primary regression are HIGH. Secondary in-contract defects are MED. The current skill makes some rare trusted-caller races NEW-REQ when beyond the item; use item scope first. The spec from the earlier review-tools lane supplies the prior design. This version binds findings to current main's native prompt and accepted evidence paths.

## State and ownership

Bind the previous answer, reviewed head and writer refutations as evidence for the current round. Store scope observations next to original findings, without generating a positive verdict. The worker owns per-run writable scratch and Cargo target leases. Preserve exact-head records, cleanup and test evidence.

Apply after the brief-context spec so this item uses its counted Rust formatter, and after the FILES READ repair spec if it has already claimed the native prompt scope. Keep the formal response tail and its existing file gate in the shared formatter. Consume the already-bound previous answer as input, with no new session capture.

## Call paths

- E1. Replace raw writer brief interpolation in `rust/pg-spawnd/src/native_writer_review.rs::review_prompt` with scoped spec fields, previous round, committed skipped items, current range, scoped replies and relevant test receipts. Ensure admitted tool-capable review gets writable scratch and Cargo target and can invoke existing Python tests.

- E2. For later changed-head rounds, compare new blocking citations to the immediately previous reviewed head. Use rename-aware head-side changed locations. Flag missing or out-of-range citations unless there is a recorded applicable exception with reproduction. Preserve already-raised findings and require judging earlier refutations. Use full-range criteria for same-head refutations or changed basis.

## Reuse

Use `rust/pg-spawnd/src/native_writer_review.rs::review_delta_base`, `review_prompt` and scoped context from the sibling brief-context item. Drive exact review validation via `rust/pg-spawnd/src/native_review_verdict.rs::review_verdict`; summarize live acceptance and rounds using `rust/pg-spawnd/src/health_cli.rs::execute`. Existing continuation policy remains authoritative.

The live baseline rubric and the base template's NEW-REQ and PROCESS handling remain the reference. This spec tests the additional previous-round hunk rule and omission of the raw writer run block, so the acceptance requires behavior missing on the pinned base.

## Tests

- X1. E1, changed. cargo target review_scope_fence::native_prompt_uses_previous_delta_and_only_scoped_writer_context. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_scope_fence.rs` (new). Use a real three-head fixture, a writer-only marker and test commands run in a worker sandbox. Inspect scope, prior answer, exact test evidence and writable scratch.

- X2. E2, changed. cargo target review_scope_fence::native_review_flags_new_findings_outside_previous_delta. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_scope_fence.rs` (new). Check earlier, renamed and current hunks, repeated findings, a verified reproduction and same-head full review, plus independent NEW-REQ and real blocker verdict controls.

## Non-goals

Keep reviewer family, placement and countability requirements. Measure the live cohort without creating an automated acceptance target.

## Open questions

- Q1. Should an open in-scope MED block by default? A. Keep the current rule, with existing authorized follow-up exceptions. B. Require an explicit operator decision establishing general MED deferral. Default A.
- Q2. Was the prior scope-fence design formally accepted on the review-tools lane? A. Import the accepted design and apply only the main drift correction. B. Use this updated draft for a design review. Default B pending an acceptance receipt.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The rendered prompt contains the rubric, previous round and delta, and omits writer-only run instructions. | X1 |
| B2 | E2 | NEW-REQ stays nonblocking, real HIGH and MED keep current gate semantics, and a newly surfaced unchanged-hunk citation produces a scope observation. | X2 |
| I1 | E1 | The operator can inspect the recorded check against the deployed contract. | judged: deployment evidence / On a real admitted head, quote one successful Cargo test and one successful pytest from the same seat. Report that cohort’s size, acceptance rate and rounds against the incident cohort. / Save the run or observed interval receipt with the item. |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/src/review_round_scope.rs`, `rust/pg-spawnd/tests/review_scope_fence.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
