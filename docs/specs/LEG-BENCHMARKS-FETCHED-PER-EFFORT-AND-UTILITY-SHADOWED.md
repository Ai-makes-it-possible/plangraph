# LEG-BENCHMARKS-FETCHED-PER-EFFORT-AND-UTILITY-SHADOWED

The concurrency fixture starts from a seeded catalog. A test-controlled pause between the cell and coding-index reads lets a second connection commit the next generation. The old reader can combine generations because its selects are ungrouped. This case needs no external benchmark acquisition.
plan_source: Accepted pipeline plan v1.1, A3 (§3). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: 11b73de7b444d3500b1d7d008e9e1be2cda164aa8f6562f945a886b349097245

tree SHA-256: 6bbbfeec84473c376e9c1155f3ce5853125d75d473eb462025e3fa206c1af935

evidence_after_deploy: Replay the protected incident bundle offline and archive the serial/parallel results, snapshot identity, required gap reasons and distinct dispatch receipt count.

## Objective

Dispatch twenty concurrent valid spawn cards from a consistent benchmark snapshot while preserving typed admission refusals.

## Decision sources

- Accepted plan §1 B18 and §3 A3, MAP2 A3 and plan review r1 B18/A3/A4 require identical inputs in the serial and parallel trials. B18 identifies concurrent false refusals as an observation. Establish causality from the captured adapter arguments, selected benchmark source, committed rows and tool returns before attributing the incident.
- The active catalog is produced by `src/plangraph/routing_support/catalog_db.py::CatalogDB::init_and_seed` as SQLite. The main reader `src/plangraph/planner/benchmarks.py::benchmark_rows_from_db` runs separate schema, cell and coding-index queries without a read transaction. Use one read-only SQLite transaction per source from schema inspection through final rows. Preserve the existing source ordering and alias precedence in `src/plangraph/spawner/bench_entry.py::benchmark_options` and the qualified-model, harness, effort and legacy-cell resolution in `src/plangraph/planner/benchmarks.py::benchmark_for_leg`.
- On the main base, `src/plangraph/planner/routing.py::plan_spawn` produces `BenchRequired` from active required legs with missing cells, and `rust/pg-spawnd/src/errors.rs` already maps it to a typed refusal. An unreadable or malformed selected snapshot produces `BenchDataError`. Keep measured rows, optional gaps and unavailable data distinct. Capture the effective required-benchmark setting, catalog seed identity and snapshot provenance in the replay. A route or dry-run result counts as preview evidence. The success count requires an actual fake-worker start and its dispatch receipt.

## State and ownership

The Rust snapshot reader owns a bounded read transaction and releases it on successful read, refusal, dry-run completion or process exit. It opens the database read-only, with a bounded busy timeout of two seconds, and produces the existing two-element JSON result of the row map and error list. Each request owns its immutable row map. Recompute the map per admission and retain it once for that request's immediate leg fallback. Existing spawn owns the run ID and lifecycle. A genuine refusal leaves no runnable record, and a dry run acquires no run lease.

## Call paths

The CLI route and spawn, Python MCP route and spawn, and Rust supervisor MCP adapter all reach the shared reader through `benchmark_options`. Cut over the existing Python reader body to one legal Rust command call and remove its now-unused implementation. The call line may bind the already required process module inline under D-7250. Transport failures remain data errors with sanitized diagnostics. The command accepts a single DB path. Preserve the existing multi-source call loop above it. Pin fixture time, catalog/leg inputs and both launch transports in replay. The affected launch-inventory consumers are E03/E04/E06/E07 and E09/E10 via the shared adapter. E08/E11/E12/E13 and E14–E19 retain their launch, retry and part checks. The change concerns the input snapshot, with no change to voting or approval. Use `Python-Edit: D-7250 Rust command cutover` on the cutover.

## Reuse

Carry the catalog view and raw legacy tables read by `benchmark_rows_from_db`, including qualified aliases and optional coding index, and reuse the workspace's bundled SQLite dependency and `rust/pg-spawnd/tests/benchmark_rows.rs` seed fixture. MAP2 locates the separate fetcher commits `a31345247` and `854c63e93`. They concern upstream acquisition and registry packaging. The main-base SQLite producer already supplies the replay input, so start on main and leave these commits with their acquisition work.

## Tests

- `benchmark_snapshot_is_atomic_across_catalog_publication` drives the public Rust command through a test-controlled concurrent SQLite publication between reads. Each response has the complete before or after version, including effort and coding index. Repeat over legacy tables and malformed schema.
- `serial_and_twenty_parallel_cards_dispatch_distinct_runs` drives actual CLI and supervisor MCP spawn into a deterministic fake worker, using the same immutable input bundle and twenty distinct card and request IDs per trial. Hold callers at a barrier. Compare classifications and snapshot provenance; verify twenty started run IDs and exactly one worker start per ID. Make the synchronised producer race a separate test phase so stable-input success cannot hide it.
- `parallel_spawn_preserves_required_and_checkout_refusals` drives both doors with the required effort cell omitted and with a private checkout and an unregistered checkout. Test the latter controls on the remote placement choice. Assert typed refusal, no dispatch, and zero reservations. Optional missing rows still take the existing optional route.
- Extend `benchmark_rows_keep_effort_harness_provenance_and_missing_values` at the public route boundary to prove legacy and measured cell evidence survives the Rust caller cutover.

## Non-goals

Keep upstream benchmark acquisition, route ranking, seat authorization, and placement eligibility under their existing owners.

## Acceptance

Run the card's two focused Rust commands. Replay an explicitly supplied protected bundle using the same fixture driver and emit a sanitized receipt with per-trial inputs, refusal classes, distinct starts and any missing evidence. If the original race cannot be reproduced, record that separately from the deterministic transaction test.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: none (benchmark input consistency has its own probe and rollback)
