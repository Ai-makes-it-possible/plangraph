# MERGE-TELEMETRY-LEDGER-D6311

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:MERGE-TELEMETRY-LEDGER-D6311`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `66e7eb1360e04d8cdaa867f29994114114b1afb800058b447040ebada0cd90d1`
- tree SHA-256. `21e1408dc61fd1e9686a15051fc9003ff805e2e3b3b74a332fb49d8638f4102b`
- evidence_after_deploy. Reconcile the backfill census from 2026-11-08 UTC with forge and archived landing evidence, then verify one ordinary queue merge and one available historical multipart batch.

## Objective

Persist one evidence-backed telemetry row per merged batch and expose distributions for measured batch-size policy.

## Decision sources

Rule 3.54 (D-6311) and rule 3.16 (D-5964) govern this per-batch ledger and its sizing consumer. D-7266 moves new landings through the protected queue. `tools/merge_batch_land.py` calls the historical receipt writer and journals advances. `rust/plangraph-cli/src/throughput.rs::collect` and `rust/plangraph-cli/src/throughput/landings.rs::store` own the current proved landing reconciliation. The supplied track B amendment truncates the dependency name after LEDGER-AUTO-FILL-S2-LAND-. Confirm that full item and its receipt before enabling write or backfill.

Shared implementation scope. Apply this part after `plangraph:IMPROVE-PROPAGATION-CHECK` within one implementation batch and one owner. These parts edit shared paths (`capabilities.toml`, `docs/throughput-telemetry.md`, `rust/plangraph-cli/src/throughput.rs`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

Extend the existing landing database and receipt import. Own the ledger schema, migration statements and persistence in `merge_ledger.rs`. Keep `database.rs` at or below 400 lines with thin schema initialization and transaction calls. Use one stable key per proved repo and batch landing, and store its batch name and ordered part/head identities, changed lines, CI run plus attempt IDs and minutes, review rounds/seats by exact head, first-part-to-merge time, red runs and splits, and attributed model cost from witnessed OmniRoute call records. Each field carries source and coverage. Distinguish known zero from unknown. Merge, historical import and retry converge on the same row, with conflict diagnosis and transactional completion. Deduplicate shared CI attempts and costs within the batch.

## Call paths

The existing Rust landing collector consumes verified landing receipts and writes the ledger row for the confirmed merge. A bounded explicit backfill uses forge records, Git and previously recorded CI/review/usage evidence without changing the forge. A read-only size query groups by proved part count and exposes denominator coverage and distributions for lines, time, review, CI and cost. Bind MERGE-BATCH-SPLIT-AND-SIZE to this output and require the chosen sample policy before deriving any threshold.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Use `rust/plangraph-cli/src/throughput/landings.rs::collect` for proven membership, `rust/plangraph-cli/src/landing_ci.rs::import` for CI attempt identity, and `rust/plangraph-cli/src/throughput/runs.rs` for run linkage. Preserve the historical Python merge helper as an evidence source.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `merge_ledger_collect_records_all_attributed_fields` | `rust/plangraph-cli/tests/merge_telemetry_ledger.rs` | new |
| `merge_ledger_backfills_idempotently_from_november_eighth` | `rust/plangraph-cli/tests/merge_telemetry_ledger.rs` | new |
| `merge_ledger_size_query_feeds_the_sizing_consumer` | `rust/plangraph-cli/tests/merge_telemetry_ledger.rs` | new |

`merge_ledger_collect_records_all_attributed_fields` drives the normal landing collector with a receipt-rich fixture. `merge_ledger_backfills_idempotently_from_november_eighth` checks mixed formats, duplicate attempts and explicit gaps. `merge_ledger_size_query_feeds_the_sizing_consumer` verifies disjoint part-count cohorts, red/split counts and insufficient evidence. The base landing report has no complete ledger or size distribution.

## Non-goals

Keep the historical merge helper, queue settings and batch mutation outside the ledger. Keep historical membership inferred from counts out of the proved denominator.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test merge_telemetry_ledger`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- What is the complete track B prerequisite and which receipt proves first-part time and split lineage? Choose the approved S2 receipt or defer those fields pending its publication. Default proposed is keep the prerequisite open and report historical gaps as unknown.
- Which file owns the active sizing consumer and what minimum sample qualifies? Use the MERGE-BATCH-SPLIT-AND-SIZE successor’s approved Rust entry or leave the query available with no size change. Default proposed is wait for that consumer and amend the card with its real path before wiring it.
