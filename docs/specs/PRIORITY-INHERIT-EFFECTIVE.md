# PRIORITY-INHERIT-EFFECTIVE

plan_source: supplied keeper digest for plangraph:PRIORITY-INHERIT-EFFECTIVE
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 751d945e84aeeb12a6d362da99d64f811d93890165cb9fe7910f0ab0825beb85
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Record one deployed ready/snapshot pair, rendered Prio cell, feeder ordering and the two daily inheritance rows from the same graph.

## Objective

Verify the landed effective-priority projection across Keeper ready and snapshot, feeder selection, web display and daily telemetry.

## Decision sources

D-6826, D-6835, D-6897 and D-6898 describe this implementation slice. The premise that ready and feeder only use stored priority is superseded by `src/plangraph/views.py::effective_priorities`, `src/plangraph/keeper/store_context.py::_ready_items` and `rust/plangraph-cli/src/feeder/selection.rs::eligible` on the pinned base. The base's later ready grouping and feeder class and age ties apply during verification.

## State and ownership

The Keeper owns the stored priority and builds the projection from the full current dependency graph. Ignore terminal nodes. Follow reverse edges transitively, detect cycles and drop the detected back edge. The maximum is the item's own or any non-terminal dependent's effective priority. Among equal ultimate source keys choose the lexicographically first; measure the longest chain that carries the value for telemetry. The ordinary priority operation and aging use own priority. Reap emits the post-aging UTC-day raised count and longest chain through existing metrics upserts.

## Call paths

Keeper reads expose the effective value and an optional source for raised items. Snapshot sparse fields and older ready rows retain their documented fallback. The feeder consumes the projected value within its existing selection class and falls back to stored priority for legacy rows. The web reads the same fields and displays the stored value, effective value and source if raised (`page_model.js:297`, `page_table_view.js:198`, `page_table_url.js:151`). Preserve readiness blockers and the current caps across filtered views.

## Reuse

Use the existing single projection in `views.py`, `snapshot_filter.py:118`, `store_reap.py::_record_inheritance`, and the feeder contract fixture. D-7207 leaves the current frozen server implementation and tests untouched for this verification pass.

## Tests

Run the existing Rust `feeder_orders_by_effective_priority` contract and Keeper parity cases in `tests/test_views_effective_priority.py` and `tests/test_keeper_effective_priority.py`. Those cases cover a direct and transitive chain, a terminal dependent, a cycle, source ties, a ready limit, and aging with post-aging telemetry. Confirm web sort order and display using the same raised and ordinary rows. Existing coverage is expected to pass on the base.

## Non-goals

Category-rank design, new scheduling tie rules and a second inheritance projection. PRIORITY-INHERIT-FROM-BLOCKED consumes this slice's evidence for umbrella closure.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test feeder_contracts feeder_orders_by_effective_priority` and `PYTHONPATH=src python3 -m pytest -q tests/test_views_effective_priority.py tests/test_keeper_effective_priority.py`. In the authorized deployed readback verify the two priority fields, displayed source, feeder order and current daily telemetry.
