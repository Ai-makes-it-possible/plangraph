# LE-SEAT-COUNTS-MISSING-LIVE-EVIDENCE-AS-WRITER-MED

- plan_source — Supplied keeper item `plangraph:LE-SEAT-COUNTS-MISSING-LIVE-EVIDENCE-AS-WRITER-MED`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `cd2394d9e916f35d6a585bc4cc4a1ef7378a5e70105d7af67d68d794f931dc75`.
- tree SHA-256 — `809e17087651bc6f3472d17adf9491b7896b9ee3e1b90c3a894493a15112de48`.
- evidence_after_deploy — Retain the evidence obligation for the deploy owner and attach its witness after deployment.

## Objective

Report post-deploy evidence gaps without charging writer fix-round counts.

## Decision sources

D-6804 and rule 3.35. The rule text in src/plangraph/review/review_brief.md:9 currently tells seats to mark an unjudged criterion MED. Supersede that sentence only for evidence that can first exist after merge or deployment. A missing pre-merge check or a test/code defect still follows the current severity policy. docs/specs/FIX-ROUNDS-ESCALATE-AFTER-THREE.md retains exact-head observation and code/test counting. Apply the same exception to the disposition wording in skills/review/SKILL.md:70 and align docs/REVIEW-METHOD.md:294 with it.

## State and ownership

Retain a separate evidence obligation linked to reviewed head, deployed witness, owner and phase. Producer emits EVIDENCE independently of severity. Preserve archived legacy verdict meaning when no type is supplied. A seat that cannot inspect the diff still cannot issue an accepted review. An evidence-only valid seat contributes zero confirmed blockers and the deploy owner receives the outstanding obligation.

## Call paths

E1. Change seat instructions and the rendered brief carried by the native writer. Pass route dry-run evidence and fast-check output paths only from the bound head’s available artifacts, with an explicit unavailable field when no pre-merge proof exists. E2. Normalize EVIDENCE at the common Rust review verdict path and structured round_progress reducer before high/med counts or REQUEST_CHANGES determine a round. Preserve independent review, exact-head and completion guards. Append head-bound route and fast-check evidence in the Rust prompt composer after rendering, so the Python template renderer retains its existing substitutions. Update the versioned template’s directions without adding a Python-owned substitution. In large existing files, use a small call-site replacement and keep new evidence logic within its owning module.

## Reuse

Use rust/worker-core/src/review_split.rs::unquoted_lines and rust/worker-core/src/review_text.rs::classify_answer for standalone verdict text, rust/pg-spawnd/src/round_progress_verdict.rs::summarize for structured admission and rust/pg-spawnd/src/native_writer.rs::high_med for the native path. Reuse existing fast-check log context in rust/pg-spawnd/src/native_writer_review.rs:297. The external plan-order caller must supply its own artifacts through the same context contract after its owner locates the versioned source.

## Tests

- **X1 · E2 · B1 · changed** — `rust/pg-spawnd/src/round_progress_tests.rs` / `evidence_only_counts_zero_without_request_changes`. Drive structured admission with evidence-only, mixed and legacy verdicts and check count, effective disposition and retained evidence.
- **X2 · E2 · B1 · changed** — `rust/worker-core/src/review_text_tests.rs` / `standalone_evidence_does_not_override_code_or_guard_failure`. Check evidence-only review, mixed blocker and evidence, quoted example and no-diff guard.
- **X3 · E1 · B2 · changed** — `rust/pg-spawnd/src/native_writer_host_review_tests.rs` / `review_prompt_includes_head_bound_route_and_fast_check_paths`. Inspect dispatch prompts for the correct head and reject reuse of stale paths.

## Non-goals

Preserve proof that can be gathered pre-merge as a review requirement. Keep live proof in deployment and the existing gates for missing runnable evidence.

## Acceptance

B1. Evidence-only verdict counts zero and does not request writer changes. Mixed cases preserve code/test blockers. B2. The exact-head brief carries both pre-merge artifacts when available and the deployment obligation survives review.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd round_progress && cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd review_prompt_includes_head_bound_route_and_fast_check_paths && cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-worker-core review_text`.

## Open questions

- Q1. How should older malformed EVIDENCE-only verdicts ending in REQUEST_CHANGES be handled? A (default) Keep archived verdicts immutable and apply normalization only to new typed output. B Normalize an explicitly tagged historical verdict after the review owner verifies its provenance. Which plan-order source populates route dry-run evidence? A (default) The owner supplies the versioned producer path and uses the shared brief contract. B Scope the producer handoff as a separate item.
