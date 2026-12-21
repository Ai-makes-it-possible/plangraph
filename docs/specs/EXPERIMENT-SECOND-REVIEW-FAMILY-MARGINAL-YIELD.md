# EXPERIMENT-SECOND-REVIEW-FAMILY-MARGINAL-YIELD

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:EXPERIMENT-SECOND-REVIEW-FAMILY-MARGINAL-YIELD`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `0440401c057e3c6c0d968e0de2783314c27987295cb0d2adf8dc714df27ce316`
- tree SHA-256. `54df99bfc748053ea894cd341793a4b6f8dbdac1c1fc4efa75cac10c2f370d91`
- evidence_after_deploy. After four weeks deliver the threshold decision or inconclusive result to the tier policy owners. No deploy needed for read-only replay.

## Objective

Measure the unique validated HIGH findings and cost attributable to the preassigned second review family on the existing strict-part cohort.

## Decision sources

Plan V7 starts at T2 after phase-one functions are ready and uses strict parts from the first draw. Consume the existing ordered blind assignment, including both required seats. `rust/pg-spawnd/src/review_part_families.rs::dispatch` owns family assignment and join behavior. `rust/pg-spawnd/src/gateway_witness.rs::record` supplies observed served identity where witnessed. The written tier from protected-base policy, bound part/head and actual served family govern eligibility. Freeze benefit, cost and harm thresholds before accessing comparative outcomes.

Shared implementation scope. Apply this part after `plangraph:EXPERIMENT-INDEXED-REVIEW-NAVIGATION` within one implementation batch and one owner. These parts edit shared paths (`capabilities.toml`, `docs/operations/windows-popup-diagnostics.md`, `rust/plangraph-cli/src/evidence.rs`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

Use one sealed assignment record per part/head with ordered seat IDs and independently recorded launch-scope evidence. The cohort owner attests order and lack of cross-seat disclosure, and an independent adjudicator validates severity and deduplicates issue identities before attribution. Preserve all assigned parts, including zero-yield and missing outcomes, in coverage. Exclude ambiguous serving identities from the paired denominator and report them separately. Restrict raw review artifacts to their existing authorization boundary.

## Call paths

Replay the existing T2 strict-part assignment through `plangraph evidence review-family-yield` at `rust/plangraph-cli/src/evidence.rs::run`. Join both terminal seat outcomes on the exact same part/head and scope. Check blind dispatch, specified order and zero experiment-driven launches against existing dispatch records. Attribute a validated HIGH to the second family only if the first did not identify the same defect and its outcome is known. Report incremental HIGH per 100 eligible pairs, incremental cost per unique HIGH, and coverage for incomplete outcomes and costs. Show zero increments and an undefined cost ratio when yield is zero.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Use exported assignment and artifact records from the `rust/pg-spawnd/src/review_part_families.rs::save_join_history` and `rust/pg-spawnd/src/review_artifacts.rs::review_text` producer paths. The authorized owner binds canonical answers and witnessed identity to exact attempts in the offline evidence export. The checker reads that export through the existing local evidence validation boundary at `rust/plangraph-cli/src/evidence.rs::process`. It calls no pg-spawnd internals.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `second_family_requires_blind_preordered_matched_parts` | `rust/plangraph-cli/tests/review_family_yield.rs` | new |
| `second_family_counts_only_incremental_validated_highs` | `rust/plangraph-cli/tests/review_family_yield.rs` | new |
| `second_family_checks_no_extra_dispatch_and_frozen_thresholds` | `rust/plangraph-cli/tests/review_family_yield.rs` | new |

`second_family_requires_blind_preordered_matched_parts` rejects swapped order, leaked inputs or differing scope. `second_family_counts_only_incremental_validated_highs` covers duplicate and unique defects, zero yield, missing outcomes and ambiguous identity. `second_family_checks_no_extra_dispatch_and_frozen_thresholds` checks excess dispatch and insufficient coverage. The base has no V7 score check.

## Non-goals

Keep assignment, eligible family order, dispatch count and binding acceptance policy with their existing owners.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test review_family_yield`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which benefit, cost and harm thresholds and minimum paired count will tier policy owners freeze? Choose predeclared fixed thresholds or ones derived from a disjoint pilot. Default proposed is the disjoint pilot and an inconclusive result if paired coverage falls below the frozen minimum.
- Which attributable costs enter the marginal numerator? Use witnessed billed cost only or allow a separately labeled compatible estimate. Default proposed is witnessed costs with missing coverage explicit.
