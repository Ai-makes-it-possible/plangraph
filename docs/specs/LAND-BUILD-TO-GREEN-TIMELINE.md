# Replay ready-to-main timing from existing records in both work modes

plan_source: Keeper digest for plangraph:LAND-BUILD-TO-GREEN-TIMELINE, Plan T1 and I-04, D-6585, D-6677 and D-6912. Imported from a91ec295f and rechecked on the base.
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: f7684bf7f6fe95bd1a60245389f8c17195298023ca72ec80ca2411d546183cf4
tree SHA-256: 1d837283c28ba3796da62644d0bd2d969a52495ac8e1c21bf915efc00e11d443
evidence_after_deploy: Archive one batch trace and one piecewise trace from stored records, plus the three historical attempt replays and one deployed read receipt with source identity, coverage and measured waits.

## Objective

Replay a ready-to-main trace in each work mode from persisted timing and attempt records, with measured waits and explicit coverage.

## Decision sources

- The digest marks LBGT-S1-STAGE-SCHEMA, LBGT-S2-PRODUCERS, LBGT-S3-CRITICAL-PATH and LE-LAND-GO-EVIDENCE-COLLECTOR done. Use their existing durable stage and attempt records. D-6912 requires replay of train 1303 and both attempts of train 1304. Use the checked-in CI fixtures in `rust/plangraph-cli/src/land/fixtures/` as described at `docs/landing-train.md:215`. The exact files are `go-ci-45581988751.json`, `go-ci-45588099867.json` and `go-ci-45591011901.json`. It also requires safe usage joins and explicit null coverage. Keep the imported spec's protected historical fixture, exact joins, observed stage bottleneck and last-ten aggregation, and scoped offline readback.
- D-7266 and D-7267 have moved current PRs to the main merge queue. Record exact integration and merged head and use main-green evidence. Preserve historical GO and train timing when recorded. Use the resolved launch plan recorded with the authoritative writer owner receipt as the sole work-mode authority. Accept only a recorded resolved batch or piecewise value from the plan's `work_mode` field (resolved by `rust/pg-spawnd/src/placement.rs::resolve_work_mode`). Return null with `work_mode_unobserved` if the historical producer or writer record did not persist that fact. The number of parts and the integration method cannot identify work mode (`src/plangraph/keeper/store_merge_locks.py::_land`, `rust/plangraph-cli/src/landing_report.rs::green_main`).
- Use a versioned JSON trace index. Each entry names the registered repo, batch key or historical train PR, exact included head or heads and scoped producer/receipt references. The trace index carries no authoritative mode field. Join the writer owner receipt to native attempt telemetry by exact writer run id equal to attempt_id (`rust/pg-spawnd/src/attempt_outcome.rs:173`), and verify the receipt's registered repo, item and expected head separately against the trace. Refuse an ambiguous or inconsistent join. Keep historical legacy attempts that lack this binding visible without joined usage or mode. Join CI using repo, run, attempt, head and job id (`rust/plangraph-cli/src/landing_ci.rs::import`). Join agent usage and alert outcomes by a durable run or producer evidence identity, never key name or the nearest timestamp. Expose aggregate counters in their native units and keep raw logs at their source.

## State and ownership

Keeper and the existing collector retain observation ownership. Consume the authenticated `timeline` response as the authoritative stage/job/acceptance projection for each batch and the existing attempt-telemetry projection for work mode and usage. Use `show` only to verify a separately identified historical train. The Rust report joins these durable records with scoped collector receipts. Fold identical deliveries by stable source identity. A valid observed pending-to-terminal progression contributes one current row. Retain failed attempts without counting duplicate or overlapping input windows. Quarantine conflicting terminal projections in the report and record their count. Missing or ambiguous timing, usage and alert inputs stay null with a reason. The imported Python ingest and schema proposal is superseded by read-only replay of the existing records under D-7207. Do not add a parallel journal.

## Call paths

Live form `plangraph landing report OWNER/REPO --telemetry --trace FILE` requires a bounded version-1 JSON index `{version:1,traces:[{batch_key,train_pr,heads,receipts}]}`. Each entry requires batch_key or train_pr, exact heads and an array of scoped receipt references identifying kind, source and id. The primary Keeper identity from `rust/plangraph-cli/src/landing.rs::execute` uses SlowKeeper for the authorized `land` actions. Use the attempt client and query shape from `rust/plangraph-cli/src/route_shadow/input.rs::attempts`. Fetch `v1/attempts?scope=telemetry&since=...` with a separate unscoped reader.
Set `PG_TELEMETRY_TOKEN_FILE` for that reader. A missing setting or a rejected reader returns a telemetry refusal. Filter telemetry to the authorized trace receipt identities before producing output. Keep repository/optional actor scope and explicit UTC half-open intervals.

Offline form `plangraph landing report OWNER/REPO --telemetry --fixture` reads only stdin and rejects `--trace`. Its version-1 envelope is `{version:1,repo,index,landing,attempts,receipts}`. The embedded index has the same schema as FILE. Landing maps batch keys to raw timeline responses and optional train PRs to show responses. Attempts contains the telemetry response object with rows. Receipts contains the captured normalized writer, alert and stage receipts keyed by the index's kind/source/id. Reject repository or identity mismatch, and parse both modes into that same envelope. Both render the same report. Keep batch and day JSON compatible. Derive ready from actual ready or acceptance evidence for the mode and green from exact main success. Report the bounds, included parts, known stage milliseconds, measured idle and unresolved coverage separately. Compute overlaps as interval unions, and report the named CI critical path, decision wait, deploy timing and alert outcome where observed. Report elapsed as null when either bound is missing. Compute the slowest measured stage per trace and over the latest ten landed traces in scope, ordered by recorded landing time and stable identity.

The envelope accepts an optional `receipt_issues` array of
`{reference,reason}` objects, where `reference` is the index's kind/source/id
triple. Preserve acquisition reasons from live input for offline replay. Accept
`reference_not_found`, `source_missing`, `source_unreadable`,
`source_too_large`, `source_invalid_json` and `source_contains_invalid_rows`.
An unresolved reference without a captured diagnostic uses `reference_not_found`.

## Reuse

Use `src/plangraph/keeper/store_merge_locks.py::_landing_timing`, `src/plangraph/keeper/store_card_updates.py::spawn_attempts`, and the identity in `rust/plangraph-cli/src/landing_ci.rs::import`. The existing `rust/plangraph-cli/src/land/timeline.rs::critical_path` provides the ordering for complete timing fixtures. Current report fixtures already exercise green-on-exact-merge. The imported design's technical requirement for a durable scoped query is served by the existing Keeper and normalized collector projections. New producers remain with LAND-STAGE-HOST-RESULT-COLUMNS.

## Tests

- `telemetry_replays_historical_attempts_and_both_current_work_modes` invokes the report with sanitized train 1303 and 1304 facts plus one synthetic batch trace and one synthetic piecewise trace. Read the three original CI exports at replay time. Assert their observed job identities and gate results independently. The checked-in CI exports contain no job intervals, ready timestamps, landing stage times, owner receipts or alert outcomes. Assert explicit missing coverage for those fields. The current-mode fixture supplies distinct ready and green times, observed waits, critical path and alert outcomes with receipts. Deployment evidence must come from recorded launches in both modes. Overlapping stages cannot double count.
- `telemetry_replays_duplicate_pending_and_terminal_observations_once` supplies duplicated source windows, a valid pending progression and a conflicting terminal value. Assert one current projection per identity, explicit conflict/null coverage and unchanged totals.
- `telemetry_scopes_live_reads_and_last_ten_landed_traces` uses the existing fixture transport to verify authorized repo-scoped queries and the same offline rendering. Test mismatched repo/attempt/head, absent usage and alert receipts and deterministic last-ten selection. The base has no telemetry mode.

## Non-goals

New producers or ingest, historical data backfill, changes to landing authority, throughput ranking and alert tuning are outside this report.

## Acceptance

Run the card command. Record the D-6912 historical replay and an I-04 comparison with one batch and one piecewise launch. Each mode must include its actual item scope, integration head, ready-to-green timing, measured waits, available alert outcomes and stable missing reasons. Run one authorized scoped read through the deployed CLI and replay the captured inputs offline. Require matching values and a reported bottleneck for each trace with sufficient evidence.
