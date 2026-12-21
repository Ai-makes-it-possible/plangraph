# PIPELINE-COMMIT-MILESTONES

- plan_source. Supplied item contract in spec batch sb6. November 21 operator order, D-6678 and rule 0.2a. SHA-256 of the supplied title 3910ae3cee6ace9113b2636b3a752753bcd43fae75713ab713c37806f10256d8
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 6d01cd0a7b05defb67a9e03bc61c8e7d2d355e748dc4694e2e194483238d40d6
- tree SHA-256. 1b267ff9405a8ecb6b7d52ea1f0b31a0e7248bf84f21231ed323efa3b000bafe
- evidence_after_deploy. After design approval, retain the replayed backfill row and three consecutive scheduled three-day reports, including coverage and any failed size guard.

## Objective

Publish reviewed main-commit milestone accounting on seven complete UTC days, subject to a commit-size guard and a three-day improvement check.

## Decision sources

D-6678 fixes the threshold ladder and seven-day average. Count non-merge commits introduced in old..new for each verified main update, timestamped by the PR mergedAt, ref-update evidence or an approved push bracket. Commit author and committer dates cannot stand in for main arrival. Seven complete UTC days have denominator seven with any running day excluded. If an observation gap prevents completeness, mark both day and window incomplete. Separately retain best day. The size guard applies to all counted commits in the window against the fixed November 14–22 cohort. Use the supplied 80% threshold, and confirm the remaining measure and population in the rule 0.2a design review.

## State and ownership

First deliver the design note and its independent review. Subsequent implementation consumes verified ref_update and main_commit inputs from PIPELINE-BASELINE-S1-GITHUB-INGEST, keeping source identity and coverage. Observe each repo/ref chain in order with immutable evidence and stable dedupe for repeated observations. A later verified correction recomputes affected windows and previous qualification. For reverts, use verified revert relations, pair the membership introduced by a merge with its revert, and apply revert-of-revert restoration exactly once. Leave unresolved relations visible and defer qualification under the reviewed policy. Commit accounting and each 3-day report retain cohort revision, sample counts, unknowns and corrections.

## Call paths

- E1. Review docs/pipeline-commit-milestones.md before any Rust accounting change. Specify cohort, statistic, normalization, trusted update precedence, revert handling and the report contract in the reviewed design.
- E2. After S1 ingests arrival evidence, pg-telemetry reads those rows and reports raw and qualified windows plus the three-day comparison. Existing throughput report remains the historical comparator. Use the already scheduled collector or an approved reporting scheduler for cadence.

## Reuse

Reuse the protected-queue update and ancestry evidence and S1's normalized facts. Preserve source rows where more than one counted commit carries the same Plan-Item key.

## Tests

- X2. E2, changed. cargo target milestones::counting_windows_use_proven_arrivals_and_revert_membership. Asserts B2's result. Twelve cases cover the midnight push and later landing, lost acknowledgement with ref proof, unobserved day, failing median of 40 and a permitted small day, revert of a nine-commit merge removing ten, revert of revert, shared Plan-Item key, add-then-remove churn, generated files, unresolved and late reverts, November 22 backfill 643 / 72 / 197.6 / 127,039, and an evidence gap on D+1. Use named subcases and hand-computed metric values.

Set PG_TELEMETRY_TEST_DSN to disposable CI PostgreSQL with the existing fixture convention in rust/pg-telemetry/tests/postgres.rs. Require the named cases to execute and fail if the fixture DSN is missing.

## Non-goals

Commit-size reduction, redefining existing throughput counters and counting a partial UTC day toward a milestone are outside scope.

Use Rust for behavior and tests. Apply D-7207 and use the D-7358 owner valve only to unblock a merge, limited to at most 10 changed Python lines per PR for deletions and one-line Rust calls.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-telemetry --test milestones -- --include-ignored`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | independent review accepts counting, dates, size and correction rules before implementation | judged: rule 0.2a design prerequisite / independent review accepts counting, dates, size and correction rules before implementation / signed review reference in the design note |
| B2 | E2 | Twelve cases cover the midnight push and later landing, lost acknowledgement with ref proof, unobserved day, failing median of 40 and a permitted small day, revert of a nine-commit merge removing ten, revert of revert, shared Plan-Item key, add-then-remove churn, generated files, unresolved and late reverts, November 22 backfill 643 / 72 / 197.6 / 127,039, and an evidence gap on D+1. Use named subcases and hand-computed metric values. | X2 |

## Open questions

- What size statistic, file exclusions and churn normalization complete R3? Default for review: use median net changed non-generated lines for the fixed cohort and window, publishing the calculation. Options: use a different reviewed statistic or a pinned generated-file policy. Confirm the meaning and units of all four backfill values.
- How does the report handle unresolved and late revert evidence? Default for review: mark qualification incomplete while unresolved and recompute affected historical windows on late proof. Option: publish provisional qualified counts alongside incomplete coverage if approved.
- Which scheduler owns the three-day report? Default: the existing collector publishing a new report row when due. Option: an approved existing reporting schedule with the same query.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
