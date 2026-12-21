# KEEPER-BASELINE-S0B-HISTORY-PARITY

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:KEEPER-BASELINE-S0B-HISTORY-PARITY` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 0bec7e7b7a5b5f1d48af9e2e67e5f0dde55188f5d249566c6de66858b51baef6
- tree SHA-256. a7a0a0e404df2c7079acfdf8b2c9f2a2c09dc5e4f74294570f0e43e0a18823d9
- evidence_after_deploy. Capture the baseline output from the sanctioned reader with two event windows and retain the full-graph parity comparison and unknown-count evidence.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Extend the keeper-only Rust baseline with keyed historical flow, WIP age, operator starvation and graph hygiene evidence.

## Decision sources

The approved second telemetry change set is the field contract. The checkout pins the requested report names in `lessons/catalogue.jsonl` and the reference definitions in `src/plangraph/keeper/store_read.py::_alerts`, `src/plangraph/keeper/oversight.py::r3_critical_idle`, `src/plangraph/keeper/store_needs.py::_needs_you` and `src/plangraph/views.py::validate`. Obtain the approved field map before freezing names, thresholds or defaults. In particular, `_alerts` distinguishes current lease, overdue review and persisted findings, R3 uses graph ancestry and latest provable time, and `_needs_you` prioritizes genuine rows over diagnostics for the same key.

## State and ownership

Use the same read-only repeatable-read transaction, schema identifier validation and transaction clock in `rust/pg-telemetry/src/lib.rs::report_client`. First extract that transaction's clock, typed row loading and commit into `rust/pg-telemetry/src/snapshot.rs`. The existing 399-line `lib.rs` retains the public report entry point and delegates to the extracted module. Add history queries only once the extraction leaves both files within 400 lines. Compute the full-graph state, dependencies and reference membership once. Apply `--since` to historical outputs declared windowed in the design. Preserve gauges for keys outside the event window and propagate unknowns from missing/unprovable timestamps, states or relationships per field. Preserve stable ordering and the existing report envelope. Fail a query as a whole on an unreadable snapshot.

## Call paths

`rust/pg-telemetry/src/main.rs` parses keeper-only and `--since`. Both CLI and PostgreSQL fixture reach `report_client`. Build history from production-equivalent schema and prove the report under the restricted reader role. Any new reader grant is scoped to the source columns and reviewed before live deployment.

## Reuse

Reuse the existing RFC3339 parsing, event scan, graph index and unknown-result envelope in `rust/pg-telemetry/src/lib.rs`. Use the named Python functions as read-only parity oracles when capturing reviewed fixture results. Keep one Rust implementation per report metric.

## Tests

`keeper_history_matches_the_reference_by_key` runs `report_client` under a restricted PostgreSQL reader. Its checked fixture pins expected keys and per-field values, including age boundaries, related operator wait and an unlinked wait, and hygiene codes on a malformed graph. `history_window_preserves_full_graph_gauges` compares two windows on unchanged fixture input and covers records before, on and after the boundary. `unprovable_history_reports_unknown_counts` covers missing and malformed evidence without silently substituting zero. Include existing flow and fanout results in the comparison.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `keeper_history_matches_the_reference_by_key` | `rust/pg-telemetry/tests/history/mod.rs` | new |
| X2 | `history_window_preserves_full_graph_gauges` | `rust/pg-telemetry/tests/history/mod.rs` | new |
| X3 | `unprovable_history_reports_unknown_counts` | `rust/pg-telemetry/tests/history/mod.rs` | new |

## Non-goals

Keep current user-facing flow and fanout output compatible. Keep the workload read-only and keep telemetry CI gate wiring in the command and CI item.

## Acceptance

Run the card command with a disposable PostgreSQL database. Require an expected key/value set and named reference mapping for each field, identical full-graph gauges across windows and explicit unknown counts.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Where is the approved second-change-set field and reference map? Default proposed: obtain and attach its revision before implementation. Option: ask the router to approve a replacement map from the named references if the approved design cannot be recovered.
- How should tests compare named reference results? Default proposed: checked, per-key reference output from one frozen fixture and one explicit as-of, with a reproducible capture procedure. Option: invoke the unchanged reference functions during fixture setup if the existing PostgreSQL lane can support them.
- Which production reader grants are required? Default proposed: derive the minimal additional columns from the approved map, then attach the approved deployment scope. Option: use existing read-only views if they expose every required datum with equivalent snapshot semantics.
