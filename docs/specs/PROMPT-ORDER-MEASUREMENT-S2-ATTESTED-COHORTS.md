# PROMPT-ORDER-MEASUREMENT-S2-ATTESTED-COHORTS

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:PROMPT-ORDER-MEASUREMENT-S2-ATTESTED-COHORTS`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `e28a36b17bcfe23e535cfae65d9d56c57a7d3948da14cf4e371b620d0c1e867c`
- tree SHA-256. `6d1600acd8e64f7d05f42b8efa4a5c2a299b3665dda7fe8ef631ed2bed2e8b9f`
- evidence_after_deploy. An independent operator attests and replays a real immutable coding-worker sample, including both nonempty cohorts and exact source receipt binding. Publish the replay command with logical input names and a counted review with zero HIGH.

## Objective

Publish a replayable coding-worker sample whose before and after prompt-order cohorts are attested by producer, deployment and dispatch evidence.

## Decision sources

The supplied S2 order records four measurement defects. The replay treated an unmarked byte-identical prompt as before and let an unchanged pre-rollout closing prompt move the cutoff, excluding a valid reorderable review. The published 39/17 counts lacked coding-worker attestation. A refusal saved a prompt before launch and incorrectly set the cutoff. The query’s emitted description disagreed with the cohort classifier. Use the historical batch 161 measurement as a reference where available. These requirements and fixtures stand on their own. The current producer contract is `docs/operations/spawner-prompt-rules.md:3`, and `rust/pg-spawnd/src/health_cli.rs::execute` lacks the measurement verb. Require explicit producer layout, deployment activation for the attested coding worker and verified dispatch before counting either cohort.

Shared implementation scope. Apply this part after `plangraph:MERGE-TELEMETRY-LEDGER-D6311` within one implementation batch and one owner. These parts edit shared paths (`capabilities.toml`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

Use read-only saved run evidence and a versioned, independently issued attestation. Bind logical worker and coding role, UTC activation, before and after producer revisions, and deployment receipt to precise run/attempt, actual dispatched leg, exact review head, prompt digest, render revision, dispatch time and underlying source receipts. Keep the attestation and raw records private and publish aggregate evidence plus an opaque receipt reference. Duplicate identical rows are one observation, conflicting evidence refuses the replay, and missing binding enters a named exclusion.

## Call paths

Register `pg-spawnd health review-order --state STATE --host WORKER --since START --until END --attestation FILE` on the existing health dispatcher. Use half-open UTC bounds. The first attested changed-layout dispatch after activation establishes the worker exposure boundary. Before requires an explicitly marked prior layout from the earlier producer and an attested dispatch before activation. After requires the deployed producer and explicit changed layout. An unmarked byte-identical prompt, unchanged pre-rollout closing prompt, or pre-launch refusal with saved prompt cannot count or set cutoff. Determine exposure before optional leg and display-window filters. Group by dispatched attempt and serving leg. Emit matched and unmatched rows, verdict and usage counts, missing/mixed usage, cached and total input with equal denominator coverage, exclusions and a query description that follows the classifier rules.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Lift compatible usage/verdict calculations from the historical slice. Reuse `rust/pg-spawnd/src/health_cli.rs::timestamp`, `rust/pg-spawnd/src/evidence.rs::regular`, `rust/pg-spawnd/src/review_health.rs::classify` and the saved record iteration already used by health.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `review_order_cli_excludes_unmarked_and_prelaunch_from_cutoff` | `rust/pg-spawnd/tests/review_order.rs` | new |
| `review_order_cli_requires_exact_worker_producer_and_dispatched_attempt` | `rust/pg-spawnd/tests/review_order.rs` | new |
| `review_order_cli_query_matches_classifier_and_counts` | `rust/pg-spawnd/tests/review_order.rs` | new |

`review_order_cli_excludes_unmarked_and_prelaunch_from_cutoff` reproduces the unmarked, unchanged and saved-refused false exposures and preserves a later valid reorderable review. `review_order_cli_requires_exact_worker_producer_and_dispatched_attempt` rejects copied artifacts, wrong worker, mixed or conflicting attestations. `review_order_cli_query_matches_classifier_and_counts` checks cutoff invariance and published counters. The historical implementation misclassifies the controls and current main lacks the endpoint.

## Non-goals

Keep prompt production, rollout, route and parent trial adjudication separate. The historical 39/17 counts remain reference evidence until attested.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_order`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Who supplies the attested worker and historical receipts? Use the attended owner’s independent proof or choose another coding-worker sample with equivalent evidence. Default proposed is accept any independently attested complete sample and leave live acceptance pending until one is available.
