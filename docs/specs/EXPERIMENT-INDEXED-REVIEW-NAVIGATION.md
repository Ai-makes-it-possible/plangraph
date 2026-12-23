# EXPERIMENT-INDEXED-REVIEW-NAVIGATION

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:EXPERIMENT-INDEXED-REVIEW-NAVIGATION`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `1771ef5ca05036c0f639e638f90e96fbc3f5daf70a7aeffe360cf5c2e3ce960c`
- tree SHA-256. `5f3fd74f08cd052b696b6660132618d5309a3acb55e1c1718a70c2783cb69398`
- evidence_after_deploy. No deploy needed for the protocol. Publish the four-week aggregate, the frozen protocol, and the decision with sample coverage.

## Objective

Measure whether indexed navigation improves observable review work on matched tasks over four weeks while preserving review quality.

## Decision sources

Plan S4 requires matched indexed and unindexed observable seats and a separate inline context-delivery check. `docs/evidence/navigation/README.md:1` and `docs/evidence/navigation/tasks.md:1` establish the existing navigation benchmark. `rust/pg-ctx/src/main.rs::navigate` is the index entry point. `rust/pg-spawnd/src/prompt.rs::is_inline_only` and `rust/pg-spawnd/src/prompt_git_boundary_tests.rs` define which seats receive a mandatory complete inline patch. Freeze the roster, task/head/part key, comparable tool modes, task and seat strata, tool accounting, auditing, and numeric thresholds before assignment.

Shared implementation scope. Apply this part after `plangraph:CATEGORY-TELEMETRY` within one implementation batch and one owner. These parts edit shared paths (`capabilities.toml`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

The experiment owner keeps one versioned assignment and scoring artifact under the existing navigation evidence workflow. One task/head/part draw links both observable arms. Preserve attempted assignments with interrupted work, missing logs, retries and exclusions. Keep delivered prompts, transcripts and audit identities in their existing restricted evidence store. Publish aggregate coverage and stable anonymous row references.

## Call paths

Add `plangraph evidence review-navigation` at `rust/plangraph-cli/src/evidence.rs::run` and take a pinned experiment export as input. Drive the existing navigation benchmark procedure for indexed and unindexed tool-capable seats using equivalent task inputs and counterbalanced assignment. Define a lookup as success only when it reaches the verified symbol/path at the sealed head. Count whole-file reads from actual tool payloads, duplicate introductions from candidate changes where applicable, confirmed findings and independently audited misses. Verify the inline delivery separately by matching the delivered patch and required header fragments to the scoped artifact and exact attempt.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Reuse the existing navigation tasks and definition probes and the report conventions in `rust/plangraph-cli/src/evidence.rs::process`. Treat `rust/pg-spawnd/src/review_artifacts.rs::review_text` as the producer’s evidence boundary. The authorized experiment owner exports resolved delivery receipts with attempt, head, scope and artifact digest. The `plangraph-cli` evidence checker validates the exported records locally. It calls no pg-spawnd internals.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `navigation_review_requires_frozen_matched_arms` | `rust/plangraph-cli/tests/review_navigation_evidence.rs` | new |
| `navigation_review_scores_observed_reads_and_quality` | `rust/plangraph-cli/tests/review_navigation_evidence.rs` | new |
| `navigation_review_checks_inline_delivery_separately` | `rust/plangraph-cli/tests/review_navigation_evidence.rs` | new |

Add a Rust report fixture and checks `navigation_review_requires_frozen_matched_arms`, `navigation_review_scores_observed_reads_and_quality`, and `navigation_review_checks_inline_delivery_separately`. Exercise missing trace, missing audit, duplicate reads, drop and inconclusive outcomes. The base benchmark does not validate a four-week matched review cohort.

## Non-goals

Keep tooling, routing and admission policy unchanged during the trial. Inline-only seats contribute context-delivery evidence.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test review_navigation_evidence`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- What numeric adoption thresholds, audit sample, and minimum matched coverage apply? Choose preregistered fixed bounds or derive them from an independent pilot and freeze them before assignment. Default proposed is the independent pilot and inconclusive below the frozen coverage.
- Which task classes can measure duplicate introductions? Score tasks with candidate edits or separately audit seeded duplication in review-only tasks. Default proposed is count on applicable edits and report the review-only denominator as unavailable.
