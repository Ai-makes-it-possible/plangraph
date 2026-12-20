# POOL-USE-COLLECTOR-AND-FILL-DISPATCHER

plan_source: supplied keeper digest for plangraph:POOL-USE-COLLECTOR-AND-FILL-DISPATCHER
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: e7b9e717983fb817299f6a202c3f88a42ddc54e1282a77330e79230c455c69b8
tree SHA-256: d25672d27f6b026357f1e9265a3c37a7bdff37e4644bb37eed8538e33bc68d1c
evidence_after_deploy: Attach the controller digest with cohort usage and per-leg counts, plus four native admission IDs from the controlled five-card acceptance run.

## Objective

Collect fresh per-leg quota and admissible demand, and fill authorized review slots through the native spawner.

## Decision sources

The digest describes a hook that the pinned `rust/worker-core/src/bin/flow-watchdog.rs` does not declare. Preserve the specified hook name and reuse `deliver`'s JSON argv and stdin boundary, with bounded execution and a structured dispatch result. `rust/plangraph-cli/src/feeder/pool.rs::pool_use_samples` owns window math. `flow_snapshot/live.rs::collect` already has the observed Keeper and host inputs. Use structured route legs and enabled seat/host policy as the authority for attribution and placement. Respect current protected route, review and quota admission. A quota average describes the observed cohort. Launch eligibility requires a confirmed current window for the chosen leg and the normal spawner checks.

## State and ownership

Publish optional `pool_use` atomically with the snapshot. Fields per pool/window/leg include usage, observation time, reset, coverage, observed live count, waiting exact review references, admissible slot count, and source freshness or unavailable reason. Reuse feeder run records for active seat identity and Keeper item key, epoch, review round and exact reviewed head for waiting identity. Count active reservations only once. Derive apparent free slots from read-only live placement/admission facts. An unknown component remains unknown and prevents launch for that leg. Keep a stable event identity per pool/window/leg and candidate set. Key each launch reservation to the exact review reference and approved leg. A stale/refused candidate releases unconsumed capacity. Reconcile a lost start response with the run ledger before any retry. Scope activation to the configured test or controller role.

## Call paths

Collector combines fresh quota observations, current Keeper review candidates including valid pinned cards, existing active runs and host admission slots. The existing watchdog timer runs the installed collector before evaluation and does not dispatch from a failed refresh. Register the installed unit family for the authorized controller role with the hook absent by default. Legacy snapshots omit `pool_use`. A fresh complete row below the existing 70 percent of elapsed pace threshold with waiting reviews and slots emits one durable finding per condition. Select at most `min(waiting, admission_slots)` distinct review seats ordered by current routed review policy, then stable item key for ties. If several eligible windows apply to one pool, emit one launch intent using all known constraining windows. The dispatcher consumes JSON only from the configured hook, obtains a fresh canonical card and head rather than using event-supplied launch arguments, rechecks route, seat limit, epoch, head and authorization, and starts via normal native review admission. Only the existing spawner makes reservations. An unset hook is observe-only. Serialize overlapping fills with the existing admission lock and preserve results by per-seat identity.

## Reuse

Formalize the snapshot and event fields and the single pace predicate in worker-core, then call that predicate from feeder telemetry and the watchdog. Keep the two callers on the same 70 percent threshold. Use the same quota adapter and `feeder::pool::pool_use_samples`, existing Keeper snapshot/detail client, feeder run inventory, and `pg-spawnd::seat_admission::admit_review_route` through normal `spawn`. Reuse active run IDs and the watchdog's durable delivery state. Preserve standard review family, current-head and host checks from `review_part_launch::start`.

## Tests

`pool_collect_matches_fresh_quota_to_live_and_waiting_legs` drives `plangraph flow-snapshot` with real collector adapters pointed at isolated fixture services. `five_waiting_at_twenty_percent_queues_one_alert_and_four_requests` drives the watchdog with a below-pace window, five eligible reviews and four slots. `five_waiting_starts_four_through_native_admission` drives the actual dispatcher and seat admission, replacing only the final process start with the existing test boundary. Repeat the same event across restart and race two ticks. Add missing roster/unknown coverage, expired reset, slot contention, replaced head, refused launch, disabled hook, and an ambiguous launch reconciled without a duplicate. Preserve all independent watchdog observations.

## Non-goals

Changing quota accounting, review policy, provider routes or opening live start on every host.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test flow_snapshot pool_`, `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test flow_watchdog_pool`, then `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test pool_fill`. Demonstrate one fixture alert and four distinct admitted runs from the actual dispatcher, with one waiting card remaining. Record the authorized controller digest showing usage, coverage and live/waiting/slot counts by leg.
