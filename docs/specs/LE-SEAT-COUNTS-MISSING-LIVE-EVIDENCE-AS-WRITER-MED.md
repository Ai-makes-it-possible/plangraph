# LE-SEAT-COUNTS-MISSING-LIVE-EVIDENCE-AS-WRITER-MED

- plan_source. Supplied keeper item plangraph:LE-SEAT-COUNTS-MISSING-LIVE-EVIDENCE-AS-WRITER-MED, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. d5e8e2c3042b741b93e8b7e6b5081b1557bffa723616db5d8d4f7f7a0ae868e3
- tree SHA-256. 99c166f15300c73aab77a3284b02687ca6a810e924acac5f02db9dcaa53ff2c4
- evidence_after_deploy. Retain the evidence obligation for the deploy owner and attach its witness after deployment.

## Objective

Report post-deploy evidence gaps without charging writer fix-round counts.

## Decision sources

D-6804 and rule 3.35. The rule text in src/plangraph/review/review_brief.md:9 currently tells seats to mark an unjudged criterion MED. Supersede that sentence only for evidence that can first exist after merge or deployment. A missing pre-merge check or a test/code defect still follows the current severity policy. docs/specs/FIX-ROUNDS-ESCALATE-AFTER-THREE.md retains exact-head observation and code/test counting. Insert a new paragraph immediately after the native-verdict rule at docs/REVIEW-METHOD.md:294–295 and before the Attended fix handoff section. State that EVIDENCE lines carry post-deploy obligations, never supply the required unquoted change-request finding, and preserve the changed-file evidence requirement for ACCEPT. The MED exception itself supersedes the older unjudged-criterion instruction at src/plangraph/review/review_brief.md:9 and skills/review/SKILL.md:70 and skills/review/SKILL.md:85 only for proof first obtainable after deployment.

## State and ownership

Retain a separate evidence obligation linked to reviewed head, deployed witness, owner and phase. Producer emits EVIDENCE independently of severity. Preserve archived legacy verdict meaning when no type is supplied. A seat that cannot inspect the diff still cannot issue an accepted review. An evidence-only valid seat contributes zero confirmed blockers and the deploy owner receives the outstanding obligation.

## Call paths

- E1. Update the seat instructions and versioned brief. Append head-bound route dry-run and fast-check output paths in the Rust prompt composer after template rendering. Use an explicit unavailable field if either pre-merge artifact is missing. Keep the Python renderer’s existing substitutions.

- E2. Parse a standalone EVIDENCE line carrying criterion, collector and deploy phase. In structured findings add a class enum. Code and test retain severity and confirmed. Evidence carries its own obligation fields and contributes no blocking severity. Normalize at rust/pg-spawnd/src/native_review_verdict.rs::review_record_answer after binding head, inspected diff and execution evidence and before writer rounds count it. A valid EVIDENCE-only seat can report ACCEPT when all current checks pass. Normalize a new typed evidence-only change request only after those same checks. Keep archived snapshots and legacy untyped outcomes immutable. Persist the raw seat answer and deploy obligation separately from the effective writer decision.

## Reuse

Use rust/worker-core/src/review_split.rs::unquoted_lines and rust/worker-core/src/review_text.rs::classify_answer for standalone verdict text, rust/pg-spawnd/src/round_progress_verdict.rs::summarize for structured admission and rust/pg-spawnd/src/native_writer.rs::high_med for the native path. Reuse existing fast-check log context in rust/pg-spawnd/src/native_writer_review.rs:297. The external plan-order caller must supply its own artifacts through the same context contract after its owner locates the versioned source.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E2, changed. cargo target pg-spawnd::round_progress::tests::evidence_only_counts_zero_without_request_changes. Asserts B1's observable. New test in rust/pg-spawnd/src/round_progress_tests.rs. Drive structured admission with new evidence-only, mixed and legacy verdicts. Prove effective writer disposition, zero blockers for evidence-only output, retained evidence and unchanged legacy replay.
- X2. E2, changed. cargo target pg_worker_core::review_text::tests::standalone_evidence_does_not_override_code_or_guard_failure. Asserts B1's observable. New test in rust/worker-core/src/review_text_tests.rs. Drive the shared verdict boundary. A standalone post-deploy evidence line contributes no blocking finding, and cannot override an uninspected diff, actual code/test blocker or quoted record.
- X3. E1, changed. cargo target pg-spawnd::native_writer_host::review_tests::review_prompt_includes_head_bound_route_and_fast_check_paths. Asserts B2's observable. New test in rust/pg-spawnd/src/native_writer_host_review_tests.rs. Verify the Rust composer adds the exact reviewed-head route dry run and fast-check output paths without relying on new Python substitutions, and rejects reuse of stale paths.
- X4. E2, changed. cargo target pg-spawnd::native_review_verdict::tests::native_review_evidence_only_obligation_keeps_head_and_guard_binding. Asserts B1's observable. New test in rust/pg-spawnd/src/native_review_verdict.rs. Use the native verdict boundary to prove evidence-only output with valid changed-file proof retains the deploy obligation without requesting writer changes. Wrong-head, failed execution and absent changed-file proof cannot gain review credit.

## Non-goals

Preserve proof that can be gathered pre-merge as a review requirement. Keep live proof in deployment and the existing gates for missing runnable evidence.

Coordinate the versioned review-method paragraph with the review-search owner. Land the review-search paperwork first when both editors would touch docs/REVIEW-METHOD.md.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | Evidence-only verdict counts zero and does not request writer changes. Mixed cases preserve code/test blockers. | X1 X2 X4 |
| B2 | E1 | The exact-head brief carries both pre-merge artifacts when available and the deployment obligation survives review. | X3 |

Run the card’s check command: `(for selected in 'binary(=pg-spawnd) & test(=round_progress::tests::evidence_only_counts_zero_without_request_changes)' 'binary(=pg-spawnd) & test(=native_writer_host::review_tests::review_prompt_includes_head_bound_route_and_fast_check_paths)' 'binary(=pg-spawnd) & test(=native_review_verdict::tests::native_review_evidence_only_obligation_keeps_head_and_guard_binding)'; do cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-spawnd -E "$selected" || exit $?; done) && (cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-worker-core -E 'binary(=pg_worker_core) & test(=review_text::tests::standalone_evidence_does_not_override_code_or_guard_failure)')`.

## Open questions

- Q1. Which plan-order source populates route dry-run evidence? A (default) The owner identifies the versioned producer path and supplies the Rust prompt composer with exact-head facts. B Scope that producer as a separate prerequisite. Existing archived verdicts remain immutable.
