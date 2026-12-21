# PIPELINE-COMMIT-MILESTONES

- plan_source. Supplied item contract in spec batch sb6. November 21 operator order, D-6678 and rule 0.2a. SHA-256 of the supplied title 3910ae3cee6ace9113b2636b3a752753bcd43fae75713ab713c37806f10256d8
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 3a56f99d2a712f3bc28f791e3c6695b11f009a0ac6182ad0852248367dc62008
- tree SHA-256. 2d162d8222ebf6a09b63c15a1ed7a723b2350a52d00b5ff4675699a8a3924fb1
- evidence_after_deploy. Require a source-backed backfill definition during design review. After approval, retain its independent replay and three consecutive scheduled three-day reports with coverage and size qualification.

## Objective

Publish reviewed main-commit milestone accounting on seven complete UTC days, subject to a commit-size guard and a three-day improvement check.

## Decision sources

D-6678 fixes the threshold ladder and seven-day average. Count non-merge commits introduced in old..new for each verified main update, timestamped by the PR mergedAt, ref-update evidence or an approved push bracket. Commit author and committer dates cannot stand in for main arrival. Seven complete UTC days have denominator seven with any running day excluded. If an observation gap prevents completeness, mark both day and window incomplete. Separately retain best day. The size guard applies to all counted commits in the window against the fixed November 14–22 cohort. Use the supplied 80% threshold, and confirm the remaining measure and population in the rule 0.2a design review.

## State and ownership

First deliver the design note and its independent review. Subsequent implementation consumes verified ref_update and main_commit inputs from PIPELINE-BASELINE-S1-GITHUB-INGEST, keeping source identity and coverage. Observe each repo/ref chain in order with immutable evidence and stable dedupe for repeated observations. A later verified correction recomputes affected windows and previous qualification. For reverts, use verified revert relations, pair the membership introduced by a merge with its revert, and apply revert-of-revert restoration exactly once. Leave unresolved relations visible and defer qualification under the reviewed policy. Commit accounting and each 3-day report retain cohort revision, sample counts, unknowns and corrections.

## Call paths

- E1. Review docs/pipeline-commit-milestones.md before any Rust accounting change. Specify cohort, statistic, normalization, trusted update precedence, revert handling and the report contract in the reviewed design. Require the source record, names, units, observed window and exact derivations for the four historical backfill fields before design approval and dispatch.
- E2. After S1 ingests arrival evidence, pg-telemetry reads those rows and reports raw and qualified windows plus the three-day comparison. Existing throughput report remains the historical comparator. Use the already scheduled collector or an approved reporting scheduler for cadence.

## Reuse

Reuse the protected-queue update and ancestry evidence and S1's normalized facts. Preserve source rows where more than one counted commit carries the same Plan-Item key.

Keep each hand-written module and fixture file at most 400 lines. The integration target loads the accounting and report cases from the files named in the tree.

## Tests

- X2. E2, changed. cargo target milestones::accounting::counting_windows_use_proven_arrivals_and_revert_membership. Asserts B2's result. New synthetic cases cover the midnight push and later landing, lost acknowledgement with ref proof, unobserved day, revert of a nine-commit merge removing ten, revert of revert, shared Plan-Item key, unresolved and late reverts, and a gap on the following day.
- X3. E2, changed. cargo target milestones::report::size_and_report_coverage_are_qualified. Asserts B2's result. New synthetic cases cover a failing median of 40, one permitted small day, add-then-remove churn and generated files. Check the three-day report's coverage and cadence.

Set PG_TELEMETRY_TEST_DSN to disposable CI PostgreSQL with the existing fixture convention in rust/pg-telemetry/tests/postgres.rs. Require the named cases to execute and fail if the fixture DSN is missing.

## Non-goals

Commit-size reduction, redefining existing throughput counters and counting a partial UTC day toward a milestone are outside scope.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-telemetry --test milestones -- --include-ignored`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | independent review accepts counting, dates, size and correction rules before implementation | judged: rule 0.2a design prerequisite / independent review accepts counting, dates, size and correction rules before implementation / signed review reference in the design note |
| B2 | E2 | Synthetic cases give hand-computed arrival, completeness, revert, size and reporting results. | X2 X3 |
| B3 | E1 | Approve the historical backfill only when its source, four fields and units are known and the arithmetic independently replays. | judged: historical source unavailable in pinned checkout / design owner supplies authoritative labels and units and the independent replay reproduces the reference row / reviewed source and replay record in the design note |

## Open questions

- What size statistic, file exclusions and churn normalization complete R3? Default for review: use median net changed non-generated lines for the fixed cohort and window, publishing the calculation. Options: use a different reviewed statistic or a pinned generated-file policy.
- Which four labels, units and source define the supplied November 22 row (643 / 72 / 197.6 / 127,039)? Default: hold design approval and dispatch until the owner supplies the provenance. The synthetic assertions stand separately from this historical evidence requirement.
- How does the report handle unresolved and late revert evidence? Default for review: mark qualification incomplete while unresolved and recompute affected historical windows on late proof. Option: publish provisional qualified counts alongside incomplete coverage if approved.
- Which scheduler owns the three-day report? Default: the existing collector publishing a new report row when due. Option: an approved existing reporting schedule with the same query.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.

## Documentation coverage

Create one canonical fragment per numbered rule. Each fragment path in the tree is the lowercase SHA-256 of its source path followed by .map. Write the corresponding rule with one trailing newline.

1. `rust/pg-telemetry/src/milestones.rs -> docs/pipeline-commit-milestones.md`
2. `rust/pg-telemetry/tests/milestones.rs -> docs/pipeline-commit-milestones.md`
3. `rust/pg-telemetry/src/milestones/reverts.rs -> docs/pipeline-commit-milestones.md`
4. `rust/pg-telemetry/src/milestones/size.rs -> docs/pipeline-commit-milestones.md`
5. `rust/pg-telemetry/tests/milestones/accounting.rs -> docs/pipeline-commit-milestones.md`
6. `rust/pg-telemetry/tests/milestones/report.rs -> docs/pipeline-commit-milestones.md`
