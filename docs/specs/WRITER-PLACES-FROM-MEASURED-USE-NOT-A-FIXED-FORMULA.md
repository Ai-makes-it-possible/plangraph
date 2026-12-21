# Use measured headroom at native writer admission

plan_source: Supplied item `plangraph:WRITER-PLACES-FROM-MEASURED-USE-NOT-A-FIXED-FORMULA`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: c657c0add9cb1b95fb5c990dc58a2d0269c22d989e794159242fb6b74a901d57
tree SHA-256: 63f1b17ec7a75606c150aa6e01a4c5dc9af0923129b36b32ab61674701e3345b
evidence_after_deploy: On the designated workstation, capture more than eight simultaneously admitted writers with the RAM, disk and queue facts that allowed it.

## Objective

Admit native writers using measured headroom and report the limiting factor on every capacity refusal.

## Decision sources

The supplied 15 December owner instruction supersedes the fixed hardware formula. `rust/plangraph-cli/src/feeder/capacity.rs::live_limits` and `::apply` already measure feeder admission. `rust/pg-spawnd/src/native_writer_policy.rs::hardware_writer_places` remains in the native policy, and `src/plangraph/spawner/overflow.py::writer_places` still calls it. Use measured available RAM, available space on the chosen work drive, writer build-wait demand, live writer records and the trusted per-host ceiling. Read deployment inputs through `rust/worker-core/src/host_profile.rs::HostProfile` and count owner-side records once. CPU pressure may pace launch batches as in the existing feeder policy.

## State and ownership

Read host observations and clocks before admission and refresh at the execution host immediately before native run registration. Reuse current placement admission serialization and build queue leases. Model turns occupy writer places but do not count as build waiters. Release provisional capacity on refusal or failed start, and reconcile starting, waiting and remote receipts through the existing owner records. Dry runs report the same factor without a reservation.

## Call paths

Make the Rust native `writer-places`, `capacity` and `record` decision consume the same budget as the feeder and host-ready projection. The host-side admission path must enforce current facts even when the candidate was placed from a stale snapshot. Changing only the feeder would leave the current native limit in effect. Keep Python implementation frozen. Dispatch of the final conversion depends on the native readiness and launch callers obtaining the measured Rust payload.

## Reuse

Extract the existing feeder budget, `HostProfile::writer_limit`, `cargo_pool::slot_limit` and `native_writer_policy::live_writer` into one shared calculation. Preserve existing project-cap semantics pending the question below. Respect the existing build-wait release and retry path under `WRITERS-NEVER-DIE-ON-A-WAIT`.

## Tests

- `measured_writer_places_allows_a_ninth_model_turn_with_headroom` drives readiness and final native admission with eight live model-turn writers and spare headroom. Changing core count alone doesn't reduce the ceiling.
- `measured_writer_places_names_ram_queue_disk_and_ceiling_refusals` varies each fact and checks every `no_writer_place` carries the factor.
- `measured_writer_places_rechecks_at_placement_target` proves stale data, duplicate origin receipts and non-build waits cannot distort the target result. Preserve the feeder's existing measured capacity regression.

## Non-goals

No literal production host configuration in the public change. No new queue, Python logic or workflow.

## Acceptance

Run the card's package checks sequentially and compare matched host snapshots before and after conversion, including the live high-occupancy proof.

## Open questions

- Which ceiling applies when a project budget conflicts with the host ceiling? The options are both ceilings apply, or project limits can replace the host ceiling. The proposed default is enforce both with the host total as an upper bound.
- How will the remaining readiness caller switch? The options are an installed Rust preparation caller as a prerequisite, or a specifically authorized one-line merge-unblock bridge under D-7358. The proposed default is Rust caller prerequisite. If a bridge is approved, rebind the write set to the exact line and include the owner decision.
