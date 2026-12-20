# Replay ready-to-main timing from existing records in both work modes

plan_source: Keeper digest for plangraph:LAND-BUILD-TO-GREEN-TIMELINE, Plan T1 and I-04, D-6585, D-6677 and D-6912. Imported from a91ec295f and rechecked on the base.
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: 11489f9c950455d8bab61a0e13cbf8b6891554313816f1aaa8dea38128b1c3b4
tree SHA-256: 735fad57b58eb80ed7b2d2a941584e55c7b76aefd921b2120727e9c1a732c1b5
evidence_after_deploy: Archive one batch trace and one piecewise trace from stored records, plus the three historical attempt replays and one deployed read receipt with source identity, coverage and measured waits.

## Objective

Replay a ready-to-main trace in each work mode from persisted timing and attempt records, with measured waits and explicit coverage.

## Decision sources

- The digest marks LBGT-S1-STAGE-SCHEMA, LBGT-S2-PRODUCERS, LBGT-S3-CRITICAL-PATH and LE-LAND-GO-EVIDENCE-COLLECTOR done. Use their existing durable stage and attempt records. The D-6912 handover (`CODEX-EFFICIENCY-SPEC.md:9` and `:15`) requires replay of train 1303's recorded CI and both recorded attempts for train 1304, including a failed attempt. It also requires safe usage joins and explicit null coverage. Keep the imported spec's protected historical fixture, exact joins, observed stage bottleneck and last-ten aggregation, and scoped offline readback.
- D-7266 and D-7267 have moved current PRs to the main merge queue. Record exact integration and merged head and use main-green evidence. Preserve historical GO and train timing when recorded. Take batch or piecewise mode from the writer's actual run record. The number of parts and the integration method cannot identify work mode (`src/plangraph/keeper/store_merge_locks.py::_land`, `rust/plangraph-cli/src/landing_report.rs::green_main`).
- Use a versioned JSON trace index. Each entry names the registered repo, batch key or historical train PR, exact included head or heads, work mode and scoped producer/receipt references. Join CI using repo, run, attempt, head and job id (`rust/plangraph-cli/src/landing_ci.rs::import`). Join agent usage and alert outcomes by a durable run or producer evidence identity, never key name or the nearest timestamp. Expose aggregate counters in their native units and keep raw logs at their source.

## State and ownership

Keeper and the existing collector retain observation ownership. Consume the authenticated `timeline` response as the authoritative stage/job/acceptance projection for each batch and the existing attempt-telemetry projection for work mode and usage. Use `show` only to verify a separately identified historical train. The Rust report joins these durable records with scoped collector receipts. Fold identical deliveries by stable source identity. A valid observed pending-to-terminal progression contributes one current row. Retain failed attempts without counting duplicate or overlapping input windows. Quarantine conflicting terminal projections in the report and record their count. Missing or ambiguous timing, usage and alert inputs stay null with a reason. The imported Python ingest and schema proposal is superseded by read-only replay of the existing records under D-7207. Do not add a parallel journal.

## Call paths

Add a telemetry variant to `rust/plangraph-cli/src/landing_report.rs::run`. The live form accepts the bounded trace index and uses the existing authenticated transport through `rust/plangraph-cli/src/landing.rs::execute`. Apply repo and optional actor/time filters on exact identity and UTC half-open intervals. Fixture mode reads the same versioned facts envelope from stdin and runs identical joins and rendering. Keep batch and day JSON compatible. Derive ready from the recorded ready or acceptance event for the mode and green from the exact main success. Report both endpoints, the included parts and each known stage's milliseconds. Compute overlap as interval unions, keep idle separate from unknown coverage and include the named CI critical path, decision wait, alert outcome and deploy timing where observed. A missing bound makes ready-to-green duration null. Report the slowest measured stage per trace and across the latest ten landed traces in the supplied scope, sorted by recorded land time then stable identifier.

## Reuse

Use `src/plangraph/keeper/store_merge_locks.py::_landing_timing`, `src/plangraph/keeper/store_card_updates.py::spawn_attempts`, and the identity in `rust/plangraph-cli/src/landing_ci.rs::import`. The existing `rust/plangraph-cli/src/land/timeline.rs::critical_path` provides the ordering for complete timing fixtures. Current report fixtures already exercise green-on-exact-merge. The imported design's technical requirement for a durable scoped query is served by the existing Keeper and normalized collector projections. New producers remain with LAND-STAGE-HOST-RESULT-COLUMNS.

## Tests

- `telemetry_replays_historical_attempts_and_both_current_work_modes` invokes the report with sanitized train 1303 and 1304 facts plus one actual batch and one piecewise trace. Pin historical CI identity from the D-6912 handover before fixture capture. Match expected ready and green times, failed/recovered attempts, known waits, critical path, actual alert outcome and source receipts. Overlapping stages cannot double count.
- `telemetry_replays_duplicate_pending_and_terminal_observations_once` supplies duplicated source windows, a valid pending progression and a conflicting terminal value. Assert one current projection per identity, explicit conflict/null coverage and unchanged totals.
- `telemetry_scopes_live_reads_and_last_ten_landed_traces` uses the existing fixture transport to verify authorized repo-scoped queries and the same offline rendering. Test mismatched repo/attempt/head, absent usage and alert receipts and deterministic last-ten selection. The base has no telemetry mode.

## Non-goals

New producers or ingest, historical data backfill, changes to landing authority, throughput ranking and alert tuning are outside this report.

## Acceptance

Run the card command. Record the D-6912 historical replay and an I-04 comparison with one batch and one piecewise launch. Each mode must include its actual item scope, integration head, ready-to-green timing, measured waits, available alert outcomes and stable missing reasons. Run one authorized scoped read through the deployed CLI and replay the captured inputs offline. Require matching values and a reported bottleneck for each trace with sufficient evidence.
