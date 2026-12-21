# PIPELINE-BASELINE-S1-GITHUB-INGEST

- plan_source. Supplied item contract in spec batch sb6. November 19 operator order and pipeline baseline plan slice 1. SHA-256 of the supplied title 596514babf7417835a57a58eb465f763d601e159c9cb6519e02ee4fb8b369435
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. cf77efaffe4ece3489e9d396b06f7d1f608df8df3b610e5d220e62d8fcb530f3
- tree SHA-256. 5f381e6c51fe02f644ddb3bcd332ff565222a015cc637e0f163dea8ae4781c1d
- evidence_after_deploy. Publish the reviewed measure definitions, fixture readback and one authorized Keeper-host ingest and query repeat that agrees with covered source rows.

## Objective

Ingest GitHub PR and attempt evidence into Postgres with durable cursors and expose covered baseline views for lead time, green wait, CI cost and fix rounds.

## Decision sources

The slice requires a reviewed design of view definitions before implementation. Use Postgres schema telemetry with pr, pr_head, ci_run by (repository, run_id, attempt), ci_job by owning attempt and job ID, ref_update, main_commit, ingest_pending, ingest_gap and baseline_daily. Preserve PR head transitions and exact source evidence. The git/forge observer may publish ref-history facts only when independently verified. A first PR observation with a new head cannot prove green or establish a missing history edge. A run that previously turned green is relevant only to the verified head, required selection and attempt window.

## State and ownership

Separation of discovery and refresh is mandatory. Discover candidate identities with bounded pagination, durable watermark and explicit overlap. Refresh all unseen attempts and each stored non-terminal attempt, including known records that became terminal without a new run ID. Advance a cursor only after the complete page scope and its normalized facts are committed. If an inner page fails, roll back its partial facts and checkpoint, publish a separately durable scoped gap, and retry using the same input bounds. Idempotent upsert with evidence identity leaves identical rows and timestamps untouched. Late data and backfilled verdicts repair only affected head/window revisions. Serialize writer ownership per repository and source; read report views under a consistent snapshot.

## Call paths

- E1. Extract the read-only gh command and paging layer from ci_watch/github.rs::Gh into a small crate. Preserve mutation and log behavior under ci-watch, and use only shared read operations from ingestion.
- E2. pg-telemetry discovery and refresh commands validate identity, normalize every run attempt and its jobs, and persist gap provenance. Separate a running refresh from observation discovery and exact-attempt retries.
- E3. pg-telemetry views report lead time, wait after the final covered green, CI job minutes and fix rounds only with approved definitions. Preserve unknown selectors, cancellation causality, mixed heads and missing ledger rows as named coverage reasons.

## Reuse

Reuse existing exact attempt handling, query_result coverage conventions and protected landing evidence. S1 owns normalized GitHub facts and schema before S2 or milestone consumers change shared files.

## Tests

- X1. E1, changed. cargo target github_ingest::ci_watch_and_ingest_share_attempt_specific_reads. Asserts B1's result. The fake gh adapter reads all pages and the attempts/jobs endpoint for the selected attempt, and ci-watch retains its current projections.
- X2. E2, changed. cargo target github_ingest::refresh_is_attempt_complete_atomic_and_idempotent. Asserts B2's result. Cover second attempt with same run ID, running-to-complete, duplicate replay without writes, a failed inner page, open gap and successful recovery/closed gap.
- X3. E3, changed. cargo target github_ingest::baseline_views_bind_heads_selection_and_landing_evidence. Asserts B3's result. Use hand results for all four views with force push, batch part with and without ledger row, unknown selector, cancellation with and without newer event, late red old head and a backfilled verdict. Unreadable input yields a gap and flagged views.

Set PG_TELEMETRY_TEST_DSN to disposable CI PostgreSQL with the existing fixture convention in rust/pg-telemetry/tests/postgres.rs. Require the named cases to execute and fail if the fixture DSN is missing.

## Non-goals

GitHub writes, CI workflow changes, polling live sources during spec review and conflating source gaps with zero activity are outside scope.

Use Rust for behavior and tests. Apply D-7207 and use the D-7358 owner valve only to unblock a merge, limited to at most 10 changed Python lines per PR for deletions and one-line Rust calls.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib ci_watch:: && cargo test --locked --manifest-path rust/Cargo.toml -p pg-telemetry --test github_ingest -- --include-ignored`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fake gh adapter reads all pages and the attempts/jobs endpoint for the selected attempt, and ci-watch retains its current projections. | X1 |
| B2 | E2 | Cover second attempt with same run ID, running-to-complete, duplicate replay without writes, a failed inner page, open gap and successful recovery/closed gap. | X2 |
| B3 | E3 | Use hand results for all four views with force push, batch part with and without ledger row, unknown selector, cancellation with and without newer event, late red old head and a backfilled verdict. Unreadable input yields a gap and flagged views. | X3 |

## Open questions

- What exact events define green wait and fix rounds? Default for design review: the final verified required green on the landed head to verified merge, and reviewed change-fixing cycles on a known head lineage. Option: use an approved alternate operational definition with separate labels.
- What source and overlap define the refresh cursor? Default: durable repository/source update cursor with configured overlap and explicit incomplete history when update evidence is unavailable. Option: a verified durable event feed plus replay if already installed.
- What CI cost unit should ship? Default: qualified executor job minutes and coverage. Option: monetary amounts only with an approved tariff or billing source.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
