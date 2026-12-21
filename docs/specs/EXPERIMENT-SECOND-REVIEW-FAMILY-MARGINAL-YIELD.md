# EXPERIMENT-SECOND-REVIEW-FAMILY-MARGINAL-YIELD

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:EXPERIMENT-SECOND-REVIEW-FAMILY-MARGINAL-YIELD`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `311e38be3c85d7c18a29c8c48c7a800eaffd8a6e9e7c9f4eb9fcd130d9876121`
- tree SHA-256. `f87a4c545043d8ea5dd9284c1f02f16a88996c57b23538dab51fee73ffcef6d9`
- evidence_after_deploy. After four weeks deliver the threshold decision or inconclusive result to the tier policy owners. No deploy needed for read-only replay.

## Objective

Measure the unique validated HIGH findings and cost attributable to the preassigned second review family on the existing strict-part cohort.

## Decision sources

Plan V7 starts at T2 after phase-one functions are ready and uses strict parts from the first draw. Consume the existing ordered blind assignment, including both required seats. `rust/pg-spawnd/src/review_part_families.rs::dispatch` owns family assignment and join behavior. `rust/pg-spawnd/src/gateway_witness.rs::record` supplies observed served identity where witnessed. The written tier from protected-base policy, bound part/head and actual served family govern eligibility. Freeze benefit, cost and harm thresholds before accessing comparative outcomes.

## State and ownership

Use one sealed assignment record per part/head with ordered seat IDs and independently recorded launch-scope evidence. The cohort owner attests order and lack of cross-seat disclosure, and an independent adjudicator validates severity and deduplicates issue identities before attribution. Preserve all assigned parts, including zero-yield and missing outcomes, in coverage. Exclude ambiguous serving identities from the paired denominator and report them separately. Restrict raw review artifacts to their existing authorization boundary.

## Call paths

Replay the existing T2 strict-part assignment through a read-only Rust evidence check. Join both terminal seat outcomes on the exact same part/head and scope. Check blind dispatch, specified order and zero experiment-driven launches against existing dispatch records. Attribute a validated HIGH to the second family only if the first did not identify the same defect and its outcome is known. Report incremental HIGH per 100 eligible pairs, incremental cost per unique HIGH, and coverage for incomplete outcomes and costs. Show zero increments and an undefined cost ratio when yield is zero.

## Reuse

Use assignment and artifact records from `rust/pg-spawnd/src/review_part_families.rs::save_join_history`, canonical review text from `rust/pg-spawnd/src/review_artifacts.rs::review_text`, and `rust/plangraph-cli/src/evidence.rs::process` for local evidence validation.

## Tests

`second_family_requires_blind_preordered_matched_parts` rejects swapped order, leaked inputs or differing scope. `second_family_counts_only_incremental_validated_highs` covers duplicate and unique defects, zero yield, missing outcomes and ambiguous identity. `second_family_checks_no_extra_dispatch_and_frozen_thresholds` checks excess dispatch and insufficient coverage. The base has no V7 score check.

## Non-goals

Keep assignment, eligible family order, dispatch count and binding acceptance policy with their existing owners.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test review_family_yield`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which benefit, cost and harm thresholds and minimum paired count will tier policy owners freeze? Choose predeclared fixed thresholds or ones derived from a disjoint pilot. Default proposed is the disjoint pilot and an inconclusive result if paired coverage falls below the frozen minimum.
- Which attributable costs enter the marginal numerator? Use witnessed billed cost only or allow a separately labeled compatible estimate. Default proposed is witnessed costs with missing coverage explicit.
