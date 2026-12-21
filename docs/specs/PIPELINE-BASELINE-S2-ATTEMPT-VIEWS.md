# PIPELINE-BASELINE-S2-ATTEMPT-VIEWS

- plan_source. Supplied item contract in spec batch sb6. November 19 operator order and pipeline baseline plan slice 2. SHA-256 of the supplied title cb217dc6831c82a5089bb43e49560a88cd4f4da9549d85b5605f819895b15893
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. a04fb0583a6daa01c5394eaaa177e72f44c047608bb74591148def098d51c1cf
- tree SHA-256. b9f89d6e4e4215eb01d33e836fb27e163c14fd0aaa5fd8150b4eee0137d78d0e
- evidence_after_deploy. Keep one week of authorized readback on the Keeper host with source coverage, missing producer reasons and matched counts per view.

## Objective

Report run outcomes, review agreement, cost, leg headroom and flake tax from typed attempt evidence with visible coverage.

## Decision sources

Require S1 plus the named producer contracts before implementing each dependent view: PG-ATTEMPT-OUTCOME, PG-ATTEMPT-CLOSE, LEDGER-AUTO-FILL, SPAWNER-SEAT-CWD reviewed head as actual reviewed commit, PLACEMENT-R7A-JOB-SCHEMA complete host records, MERGE-TELEMETRY-LEDGER-D6311 batch rows, usage event ID and run-to-session mapping, and typed review request ID, reviewed head and scope. Join role, leg, PR, reviewed head, attempt and CI-run identifiers only using the validated producer versions. For unavailable contracts report unknown with source name, count and coverage. Use S1 telemetry.ingest_gap on forge views.

## State and ownership

Keep producer identifiers and revisions under stable keys. Read from one Postgres snapshot. Deduplicate usage by event ID and join through a unique verified run/session mapping. Ambiguous identity contributes to unknown and zero times to the measured sum. Pair reviews only when request, head and canonical scope match, keeping families separate. Treat split path groups independently and count a mixed-failure job as zero classified flake time for that job. Distinguish complete zero activity from incomplete measurement and retain unknown costs separately.

## Call paths

- E1. Extend pg-telemetry's report with outcome counts and denominators, matched review decisions, per-leg outcome/cost and headroom summaries, and classified flake tax. Render names and counts for every missing contract.
- E2. Use the typed usage input once, with exact IDs and authoritative run/session mapping. Overlapping exported sources are witnesses for one event; conflicting records become unknown.
- E3. Bind CI and review joins to the S1 attempt key and exact reviewed commit and scope. Keep archived reruns and old heads observable without marking the current head red.

## Reuse

Read typed projections from their named owners and the existing merge ledger. Reuse the current report's query_result pattern and attempt-aware CI flake evidence. Keep S1/S2 schema edits sequential.

Use the S1 read-only report role and authorized migration owner for view creation. The tree includes canonical docs-map fragments for S2's new source and tests.

## Tests

- X1. E1, changed. cargo target attempt_views::outcomes_and_headroom_show_missing_named_contracts. Asserts B1's result. Hand-computed counts over roles, legs, missing host records and missing attempt or batch contracts. Exercise every view's complete zero versus incomplete output.
- X2. E2, changed. cargo target attempt_views::overlapping_usage_is_counted_once. Asserts B2's result. Exact shared event IDs dedupe and ambiguous event/session matches become unknown without inflating totals.
- X3. E3, changed. cargo target attempt_views::split_review_scopes_and_mixed_failure_do_not_inflate_views. Asserts B3's result. Same head with distinct path scopes gives no pair; matched independent review scopes produce the expected agreement. Mixed failure contributes no flake time; pure proved flake contributes the measured duration.

Set PG_TELEMETRY_TEST_DSN to disposable CI PostgreSQL with the existing fixture convention in rust/pg-telemetry/tests/postgres.rs. Require the named cases to execute and fail if the fixture DSN is missing.

## Non-goals

Reconstructing missing producer truth from public text, implementing upstream contracts here or changing admission and review verdicts is outside scope.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-telemetry --test attempt_views -- --include-ignored`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Hand-computed counts over roles, legs, missing host records and missing attempt or batch contracts. Exercise every view's complete zero versus incomplete output. | X1 |
| B2 | E2 | Exact shared event IDs dedupe and ambiguous event/session matches become unknown without inflating totals. | X2 |
| B3 | E3 | Same head with distinct path scopes gives no pair; matched independent review scopes produce the expected agreement. Mixed failure contributes no flake time; pure proved flake contributes the measured duration. | X3 |

## Open questions

- What reporting unit and denominator define leg headroom? Default: observed available versus eligible slots/minutes from the approved leg-capacity producer with coverage shown. Option: use an approved quota-window denominator and publish it explicitly.
- How are missing or ambiguous priced usage events displayed? Default: show measured cost plus an unknown-cost count and names of missing contracts. Option: a separately labeled estimate if a reviewed tariff source exists.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.

## Documentation coverage

Create one canonical fragment per numbered rule. Each fragment path in the tree is the lowercase SHA-256 of its source path followed by .map. Write the corresponding rule with one trailing newline.

1. `rust/pg-telemetry/src/attempt_views.rs -> docs/pipeline-baseline-telemetry.md`
2. `rust/pg-telemetry/src/attempt_views_sql.rs -> docs/pipeline-baseline-telemetry.md`
3. `rust/pg-telemetry/tests/attempt_views.rs -> docs/pipeline-baseline-telemetry.md`
4. `rust/pg-telemetry/src/attempt_views_metrics.rs -> docs/pipeline-baseline-telemetry.md`
