# REVIEW-EVALSET

- plan_source. Operator item Reviewer eval set: recall, precision, false positives and approve-all rate per seat leg, rescored on prompt, REVIEW.md, model or seat-order change SHA-256 823d186780cc108690ce4050f794dad9adb98ceecc51592203e4f64b60e2fec3
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 545666c3e7a060b17a3e274647baeb431a09a04b0e1623476964dc63ed5b3bbd
- tree SHA-256. b444a6bff94fa70ef942cb1045a3a5e367aa165d183117caa78046065cc0af85
- evidence_after_deploy. Run the production-format scorer on the authorized corpus using two non-Claude review seats. Store verified Keeper measurements tied to the exact evaluation identity. The operator should confirm the missing clause after '2 non-Claude' before live closure.

## Objective

Measure each review leg against a versioned corpus and require fresh qualifying metrics when the review inputs change.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “Reviewer eval set: recall, precision, false positives and approve-all rate per seat leg, rescored on prompt, REVIEW.md, model or seat-order change”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Use the operator-answered plan-v2 excerpt in the brief. The cited throughput investigation is unavailable in main, so link confirmed findings and revert commits by reference after the historical source is available. Preserve at least five seeded defects including two cross-file cases, at least five clean diffs, and at least 20 seeded-defect cases per measured leg as the visible Done clause requests. Corpus rows carry immutable inputs, expected class/location/trigger, evidence source and matching rule.
- Score recall, precision, false-positive rate, repeated findings, cross-file catches, approve-all rate, accepts with zero evidenced findings, false passes linked to miss ledger, useful and acted-on findings, role adherence, grounding, uncertainty, contract adherence, latency and tokens. Report numerators and denominators alongside rates. Count acted-on findings only when linked to a change in the fix delta. Unchecked claims are UNVERIFIED.
- Measure approve-all as the fraction of completed, predeclared mixed case groups for which every case receives a canonical ACCEPT. Each group contains at least one defective and one clean case. Require the predeclared minimum complete-group count before qualification, and report incomplete groups separately. Compute recall over expected defect findings and false positives over clean cases. These metrics have separate denominators.
- Exclude a leg from counting when recall is below 0.6, false-positive rate exceeds 10%, or approve-all exceeds 20%. Boundary equality passes that particular check. Missing denominators or insufficient coverage leave the record unqualified.
- For HIGH reviews compare the same cases, exact served model and prompt except for a deterministic changed-symbol caller list. Adopt only with higher cross-file recall and no precision loss.

## State and ownership

- Tie the record to the corpus revision, review prompt and tail bytes, REVIEW.md activation and bytes, tools, seat order and exact served model/version. Any material change invalidates the older eligibility receipt and triggers a rescore before a vote can count.
- Keep per-case artifacts separately from a bounded metric receipt. Use a stable evaluation key on authenticated Keeper writes. Reconcile retries via the existing outbox/read-back semantics. Dry runs and interrupted or incomplete evals cannot publish a qualifying receipt.

## Call paths

- E1. Expose `plangraph review evalset run --leg X` through `rust/plangraph-cli/src/review.rs`. This new Rust command implements the requested evaluator. Fixture scorers and authorized live dispatch consume the same parsers.
- E2. Require the fresh receipt in `rust/pg-spawnd/src/placement.rs::route` and `rust/pg-spawnd/src/review_route.rs` before a leg qualifies for counting. Use REVIEW-MD-FINDINGS for fields and REVIEW-BLOCK-RULE for evidence classifications. Share the review CLI files sequentially with those items.

## Reuse

- Use `rust/worker-core/src/review_split.rs` verdict parsing, structured review and fix receipts, and `rust/plangraph-cli/src/keeper_outbox/transport.rs` for existing authenticated delivery and read-back conventions. Use existing routing dispatch for scorer live seats rather than a second harness.

## Tests

- X1. E1, changed. cargo target review_evalset::evalset_scores_versioned_corpus_and_publishes_keeper_receipt. Asserts B1's at least 20 defect cases plus five clean cases, true and false matches, all metric denominators and typed Keeper read-back
- X2. E1, changed. cargo target review_evalset::evalset_rejects_stale_or_out_of_threshold_leg. Asserts B2's independent threshold boundaries, exact identity and invalidation on prompt, tail, guide, tools, order or model change. Include equal-recall cases with different all-approve group counts.
- X3. E1, changed. cargo target review_evalset::evalset_caller_list_requires_recall_gain_without_precision_loss. Asserts B3's a paired HIGH fixture accepts a recall increase only when precision is preserved
- X4. E2, changed. cargo target review_evalset_eligibility::supervisor_uses_fresh_qualifying_leg_receipts. Asserts B4's actual supervisor route admits a qualified leg and excludes the same leg from counted seats on missing, stale or failing receipts

## Non-goals

- Keep source and tests in Rust. These fixtures are for correctness review; the eval runner should not require production repositories or network access in its tests.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies at least 20 defect cases plus five clean cases, true and false matches, all metric denominators and typed Keeper read-back. | X1 |
| B2 | E1 | The fixture verifies all specified threshold boundaries, exact identity and invalidation on prompt, tail, guide, tools, order or model change. | X2 |
| B3 | E1 | A paired HIGH fixture selects the caller list only for a recall increase with preserved precision. | X3 |
| B4 | E2 | The pg-spawnd route qualifies a leg with matching fresh passing evidence and excludes missing, stale and failing evidence. | X4 |

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test review_evalset && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_evalset_eligibility`

Update `docs/REVIEW-METHOD.md`, `docs/routing.md` for the affected entry points and committed documentation map.

Map the new Rust sources and tests to the corresponding guide with the source-keyed fragments in the write set, using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Open questions

- Confirm the predeclared mixed-group count needed for a qualified approve-all rate. Options are one fixed partition of the corpus or repeated complete passes through the same partition. Default to one versioned partition with at least five groups, each mixing clean and defective cases. Confirm the truncated two-non-Claude clause and access to confirmed historical findings.
