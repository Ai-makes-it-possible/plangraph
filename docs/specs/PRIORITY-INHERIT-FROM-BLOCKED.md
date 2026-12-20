# PRIORITY-INHERIT-FROM-BLOCKED

plan_source: supplied keeper digest for plangraph:PRIORITY-INHERIT-FROM-BLOCKED
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 78923615c082d2e71eb8b5fd3e167a504362c951cf8508591dd509e0aa2d0a19
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Attach the implementation slice proof and the same transitive scenario across ready, feeder, web, aging and telemetry.

## Objective

Close the operator's priority inheritance outcome using a single end-to-end proof that lower-priority blockers inherit priority from the work they unblock.

## Decision sources

The operator's November 24 requirement is implemented through the PRIORITY-INHERIT-EFFECTIVE slice. The digest's premise of no effective priority is stale at the pinned base. Use `src/plangraph/views.py::effective_priorities` and the paired slice spec as the source of behavior. Correlate exact main and installed revisions with the Keeper proof before closing this umbrella.

## State and ownership

Keeper owns the graph and stored priority. Use one snapshot and read-only replay for parity. In the fixture a priority-ten dependent raises the priority-eight blocker through a priority-nine intermediate node, and comes ahead of otherwise comparable own-priority-nine work. Complete or cancel the dependent in the fixture and observe recomputation to the maximum surviving own or inherited value. Reap records the post-aging daily count and longest chain through `store_reap.py::_record_inheritance`; the fixture's stored values change only through explicit priority or aging operations.

## Call paths

Trace the same key from `ContextMixin::_ready_items` and the snapshot to feeder selection and web sort/display. The raised cell includes `priority_via` as the decisive item key (`page_table_view.js:198`). Read the daily rows and the original priority values after projection and recovery. Reuse the implementation slice's proof, with an explicit evidence link if the umbrella has a separate current Keeper epoch.

## Reuse

Link the PRIORITY-INHERIT-EFFECTIVE verification and the repository's existing consumer test rather than adding another mapping or counter.

## Tests

Run `feeder_orders_by_effective_priority` and reuse the same graph replay for terminal removal, cycle detection, tie-source selection and post-aging telemetry. Capture displayed source and the ordering of a legacy ready row with no projected value. The gaps to close here are the umbrella evidence and current deployment readback.

## Non-goals

A second implementation, additional changes to priority ordering, or retroactive edits to incident data.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test feeder_contracts feeder_orders_by_effective_priority` and attach the PRIORITY-INHERIT-EFFECTIVE evidence for all four operator criteria. Unblock PH-ORCH-SETUP-B only after verified deployed readback and Keeper closure of this umbrella.
