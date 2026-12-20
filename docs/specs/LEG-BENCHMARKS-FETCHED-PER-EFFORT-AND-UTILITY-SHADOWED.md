# LEG-BENCHMARKS-FETCHED-PER-EFFORT-AND-UTILITY-SHADOWED

plan_source: Supplied keeper digest (Plan A3), PIPELINE-REVIEW-SLOT-BOOTSTRAP, and the benchmark paths at the pinned base.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: e88b009bd711a9b2008f4da1c069f59b5edf42336ebf4e86104615b62c0958a2
tree SHA-256: 78b134c1c60d035285983afc4a871157e1fe8a9d50169cc168245cabdd2ff3b2
evidence_after_deploy: Record serial and fourteen-request parallel route-only comparisons over one catalog revision, with any real evidence gaps and the shadow report linked to that revision.

## Objective

Make parallel spawner admission use the same per-effort benchmark evidence as serial admission and record utility rankings in shadow mode.

## Decision sources

The digest reports eight gaps among fourteen concurrent calls and successful serial retries. The cause remains open. Capture the inputs and actual refusal kind before attributing the incident. At base, `src/plangraph/spawner/bench_entry.py::benchmark_options` resolves paths and overlays whole model entries. `src/plangraph/planner/benchmarks.py::{benchmark_cells,benchmark_for_leg,benchmark_rows_from_db}` provide the preferred view, exact model/effort/harness matching, legacy compatibility and strict distinction between storage error and missing cells. Preserve these identities, typed nulls and provenance. Use explicit aliases only. Explicit DB arguments win over the configured and default paths. Merge multiple requested DBs by cell key in caller order, with later files taking precedence for matching keys only. Keep coding index as model-level evidence.

Use a checked-in declarative leg-to-source mapping, keyed by exact catalog model, effort and harness, to fetch the existing benchmark source's variant with its original score, source identity, date and version. An unmeasured or unusable source row is a named gap. The collector never substitutes a neighboring variant. Use the compatibility rules for legacy rows at the base. Treat commits ecb92e42d and 3550df561 as reference implementations available in Git objects. Recheck their assumptions at the pinned base before reusing Rust. Keep repository D-7207 and the existing ranking policy.

## State and ownership

The catalog writer owns publication. Fetch and validate the whole configured batch before opening the write transaction. Publish via the existing catalog measurement table and preferred view in a single transaction so readers see the previous or next complete set. A failed fetch, invalid identity or failed commit preserves the prior rows. A missing measured variant is distinct from an import failure. Reader operations open one private read-only SQLite connection per DB, start a consistent read even when looking up view metadata and model-level columns, and return an immutable evidence bundle per request. A missing default file follows current opt-in behavior. Explicit unreadable paths, invalid schema and exhausted SQLite busy waits surface as `BenchDataError`. Strict real gaps surface as `BenchRequired`, including candidate identities. Retain refusal diagnostics across the CLI and MCP boundary.

Write utility shadow records under the existing spawner state directory with locked single-record appends, keyed by route decision and role. Use request evidence only, with stable policy tiebreakers. Record actual order, hypothetical order, evidence identity and missing or ineligible inputs. Shadow write errors may emit a bounded diagnostic and have zero effect on admission. Redact request text, credential material and local paths from shadow records.

## Call paths

Port the shared `benchmark_options` entry through a single Python call line to the Rust snapshot command. Pass the existing strict flag, DBs and alias metadata through the boundary and preserve the options shape and exception translation. This boundary serves `src/plangraph/spawner/cli.py:432` and `src/plangraph/spawner/mcp.py:301`. Review fan-out and reroute must carry the same supplied evidence through `SpawnService._route` and `seat_spawn.py:932`. Remote execution consumes controller admission as in `seat_spawn.py:445`. Keep the snapshot read finished before planning or launch; the planner receives the existing rows shape.

Emit the hypothetical ranking at `rust/pg-spawnd/src/placement.rs::route` with the actual route, using the same resolution as `rust/plangraph-cli/src/route_shadow/input.rs`. Cover native preview and the dispatch route without double logging when one delegates to the other. Offline `route-shadow` can read existing outcome logs and the new shadow records, with missing evidence and sample counts explicit. A preview must never launch a seat.

## Reuse

Extend `route_shadow` and its SQLite input rather than adding another utility formula. Preserve current safety and family gates, the fixed bootstrap order and the existing measured-data precedence. Use the existing snapshot schema, strictness contract and fixture harness.

## Tests

- `parallel_and_serial_strict_admission_use_identical_effort_cells` drives fourteen concurrent route-only and dry-spawn requests and serial controls with identical frozen inputs. Use a barrier and a concurrent catalog writer to assert each request is internally consistent, uses exact harness/effort rows and retains real gap reasons. Exercise both CLI and native MCP-facing adapter paths with the existing fixture. Compare full candidate/evidence/refusal outputs.
- `bench_fetch_rolls_back_invalid_batch` drives import twice and a mid-batch failure. Assert unchanged old readback, idempotent replay and preserved provenance and nulls. Cover legacy tables and two DBs with disjoint efforts plus one exact precedence collision.
- `route_shadow_rank_cannot_change_admission` gives two candidates whose utility order differs from fixed policy. Assert identical actual admission and chosen leg with and without shadow, one structured comparison, and unchanged behavior when logging fails.

## Non-goals

Extra benchmark sources, utility-based live ranking, threshold tuning, and treating the incident count as proof of a concurrency bug.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test bench_fetch --test route_shadow && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test benchmark_rows
```

Coordinate the shared route entry point and fixture paths with MODEL-PROVIDER-ORDER and LEG-KIMI-K3.1-PRO-REVIEW-SEAT. Give overlapping paths to one writer or dispatch their changes in sequence after rebasing each dependent brief.
