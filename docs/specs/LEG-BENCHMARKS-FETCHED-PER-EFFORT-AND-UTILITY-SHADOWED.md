# LEG-BENCHMARKS-FETCHED-PER-EFFORT-AND-UTILITY-SHADOWED

plan_source: Accepted pipeline plan v1.1, A3 (§3). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: db5808339e30dc9bea4ef2a55c222ae5c29ac097405709b09dfcbc75542437a3

tree SHA-256: a837e3576bec1e242faebf843d03120651c61031741fce38ba951a449bb20d88

evidence_after_deploy: Replay the protected incident bundle offline and archive the serial/parallel results, snapshot identity, required gap reasons and distinct dispatch receipt count.

## Objective

Dispatch twenty concurrent valid spawn cards from a consistent benchmark snapshot while preserving typed admission refusals.

## Decision sources

- Accepted plan §1 B18 and §3 A3, MAP2 A3 and plan review r1 B18/A3/A4 require identical serial and parallel inputs. Establish causality from captured arguments, committed catalog rows and tool returns before attributing the incident.
- The SQLite catalog is produced by `src/plangraph/routing_support/catalog_db.py::CatalogDB::init_and_seed`. Preserve the current view, raw legacy tables and coding index under one read-only transaction per source from schema inspection through final rows. The one-line replacement of `benchmark_rows_from_db` passes the ordered `DEFAULT_LEGS` mapping as JSON pairs of model and harness, derived from the registry in `src/plangraph/planner/legs.py:128`. Rust applies the existing per-source first-match aliases in `src/plangraph/planner/benchmarks.py:123` after reading all explicit rows. Later sources overwrite earlier rows, including aliases made in that later source, and `bench_entry.py::LEG_BENCHMARK_MODEL` fills leg IDs only after that merge and only where they are absent. Keep `benchmark_for_leg`'s qualified, harness, effort and legacy-cell semantics.
- Required missing measurements and malformed/unreadable selected data keep their existing public shapes. CLI route/spawn errors retain exit 3 and the saved record's `BenchRequired` or `BenchDataError` when a record is written. Python MCP exception responses keep -32602, the concrete type, exit 3 and required legs for `BenchRequired`; returned refused records keep their type, run ID and stored/default exit. Supervisor MCP adapter exits keep -32602, `BenchmarkError`, exit 3 and empty legs (`rust/pg-spawnd/src/placement.rs:60`, `errors.rs:43`, `tests/placement_tools.rs:260`). The supervisor's refused-record conversion keeps concrete type, run ID, recorded exit and legs (`errors.rs:66`). Optional gaps remain ordinary route inputs.

## State and ownership

For in-process CLI/Python MCP admission, the request owns its immutable row/error result and passes it through the existing route/spawn options. For supervisor operations, create one request-owned set of sealed SQLite copies, in source order, from committed read snapshots using SQLite backup, including WAL-visible rows. Resolve source selection once, preserving the explicit paths and the default selection of `bench_entry.py:19`, with explicit empty versus unreadable distinguished. Share the selection and copy logic in `pg-worker-core` with the snapshot command; use read-only source connections and a two-second busy bound. Adapter processes reopen only those copies, so they reconstruct identical aliases from the same config. The supervisor owns a private temporary directory and passes its versioned descriptor (ordered entry labels, paths/digests, required setting and snapshot identity) through the internal adapter envelope, outside public cards and MCP arguments. The Python benchmark boundary consumes it via the Rust compatibility command. The direct-source path keeps source selection, opening errors and absence in that same command. Keep alias policy in the one ordered registry input sent by each Python compatibility caller. Strip the descriptor from harness children and normal output. Retain the copies until the final synchronous dispatch or fallback finishes, including prelaunch refusal paths, and close them on all exits. Crash cleanup removes only dead-owner captures using the supervisor's run-state cleanup seam. Dry-run may read temporary snapshots and releases them without a run lease.

## Call paths

Use the shared reader from public CLI and Python MCP route/spawn, and from supervisor route and checkout spawn. Keep the existing Python interfaces `benchmark_rows_from_db(path)` and `benchmark_options(require_bench, bench_db)` as one Rust call line per cutover with `Python-Edit: D-7250`. Keep `benchmark_cells` for the live catalog producer. Internally carry the request snapshot through `spawn::spawn`, `fallback_seats` and `cover_with_fallback`; the latter re-enters `placement::route` at `rust/pg-spawnd/src/spawn.rs:260` through a new adapter process (`placement.rs:188`). Pass it into each route/checkout adapter and any immediate split or weak-pair branch that reroutes from the same admission. An independent spawn or later retry that starts a new admission gets a fresh snapshot. Validate descriptor binding and refuse an invalid supplied descriptor with the existing data-error shape. Launch inventory E03/E04/E06/E07/E09/E10/E12 receive the pinned benchmark inputs, including immediate fallback consumers through E11 and E14–E19 where they reuse that admission.

## Reuse

Carry the catalog view and raw legacy tables read by `benchmark_rows_from_db`, including qualified aliases and optional coding index, and reuse the workspace's bundled SQLite dependency and `rust/pg-spawnd/tests/benchmark_rows.rs` seed fixture. MAP2 locates the separate fetcher commits `a31345247` and `854c63e93`. They concern upstream acquisition and registry packaging. The main-base SQLite producer already supplies the replay input, so start on main and leave these commits with their acquisition work.

## Tests

- `benchmark_snapshot_is_atomic_across_catalog_publication` drives the public Rust snapshot command against a second SQLite connection publishing between cell and coding-index reads. Assert all-before or all-after, including legacy and malformed-schema cases.
- `benchmark_alias_precedence_survives_ordered_sources` drives the CLI route and Python MCP option path with duplicate bare models in different harnesses, explicit bare and leg-ID collisions, reversed source ordering, and a later source generating an alias over an earlier explicit row. Assert the existing per-source and post-merge precedence, measured effort/harness, legacy cells and provenance. Retain `benchmark_rows_keep_effort_harness_provenance_and_missing_values`.
- `serial_and_twenty_parallel_cards_dispatch_distinct_runs` drives the CLI and supervisor MCP into an actual deterministic fake-worker start. Hold twenty callers at a barrier with unique IDs. Assert twenty unique, single-start receipts and the same catalog identity and classifications as the serial run.
- `supervisor_fallback_keeps_admitted_snapshot_after_publish` causes an immediate host refusal, publishes materially different rows, and drives the real fallback route adapter. Assert the fallback uses the first capture and an independent request sees the new version. Exercise both weak-pair and post-first-attempt fallback.
- `public_benchmark_errors_preserve_door_specific_shapes` drives CLI, Python MCP, and supervisor MCP (adapter exit and refused-record paths) with missing required and malformed inputs, asserting the status/type, exit, legs and run ID fields above. Test both private and unregistered checkout refusals without worker start or held reservation, and optional missing data without a benchmark refusal.

## Non-goals

Keep upstream benchmark acquisition, route ranking, seat authorization, and placement eligibility under their existing owners.

## Acceptance

Run the card's Rust targets. The trusted operator runs `plangraph benchmark-replay export --capture DIR --bundle DIR` on a protected capture directory supplied by the incident owner. The exporter consumes captured CLI argv and MCP JSON requests/responses, run/start receipts, selected leg/catalog config and SQLite files from the actual publication. It validates a v1 manifest with version, capture ID, frozen UTC milliseconds, ordered relative DB names with SHA-256, registry/config digests, effective required flags, relative card/adapter-input and start-receipt files, and explicit source gaps. Capture copies use the same snapshot reader. The executable fixture driver runs `plangraph benchmark-replay run --bundle DIR` offline using the supplied clock and synthetic execution backend for CLI and supervisor MCP. Report snapshot ID, missing sources, classification and distinct starts per trial. Reject member escapes and digest mismatch. A capture missing the original snapshot or request evidence reports an uncovered incident and still permits the deterministic transaction test. Archive only the sanitized summary.

Add source-to-doc mappings for the new Rust paths. Synthetic fixtures belong in the repository. Protected bundles stay outside it. Use `Gate-Edit: D-7247` for protected gate-path changes.

Implement A3 before A4 in one batch-4 PR. A12 remains the earlier P10 repair.

Ship with: WRITERS-NEVER-DIE-ON-A-WAIT
