# USAGE-LIMIT-EVIDENCE-NEVER-OLDER-THAN-6-HOURS

- plan_source. Supplied sb7 order of 2026-12-21, keeper item plangraph:USAGE-LIMIT-EVIDENCE-NEVER-OLDER-THAN-6-HOURS (owner order of December 15, six-hour cap). Source digest SHA-256 abe62afbab0d09919197d9b1d540d46796202e72b581d5ad8099478875d9e056 (of the earlier plan_source line)
- base commit. cb53b6010bdb3307df0fbb5c6a7e8a4e4812aa71
- card SHA-256. c16ec291143c72ec32f8d3d717275fcc5f3e74db0031871d61fc77f1f7e5715d
- tree SHA-256. 7df8d94cd77b7bc57b7fe2a8ff22bef9ba1535d7add0e11dfa345a45e0455a4c
- evidence_after_deploy. Verify the effective deployed consumers against 7-hour-old evidence, a valid recent measuring receipt, and the remeasured or removed OpenCode catalog cap.

## Dispatch prerequisites

- Item plangraph:STABILITY-W3-BUILD-CAPACITY-MEASURED-AND-CACHE-VERIFIED
- Item plangraph:PLACEMENT-R11-ROUTING-PORT
- Held at dispatch false

## Objective

Require fresh dated usage-limit and capacity measurements for routing, admission and seat decisions.

## Decision sources

The supplied December 15 owner order caps age at six hours. Use the measurement clock, not import, retry or copy time. Enforce a configured maximum age at or below six hours, allowing tighter owner limits. `rust/plangraph-cli/src/feeder/quota.rs::windows` already filters feeder snapshots by an allocated age. `catalog/ai-registry.json:2025` and `catalog/ai-registry.schema.json:636` describe the free concurrency cap with a prose measurement date at `catalog/ai-registry.json:2028` and no structured `measured_at`. `docs/site-scripts-inventory.md:53` describes the quota-facts publisher and its planned Rust port.

Order and shared paths.

- `plangraph:STABILITY-W3-BUILD-CAPACITY-MEASURED-AND-CACHE-VERIFIED` goes first on `catalog/ai-registry.json` and `docs/ci-gate.md`; this item goes after it.
- `plangraph:PLACEMENT-R11-ROUTING-PORT` is the Rust port of the routing and launch decisions and goes first on `route_planner.rs`, `launch.rs`, `runs.rs` and `docs/routing.md`; this item then adds the age-predicate calls there. R11 leaves the Python modules importable (its spec, line 17 of the Keeper item PLACEMENT-R11-ROUTING-PORT), so it does not retire the Python readers; D5 names them and the follow-up that does. This item changes no Python (D-7207).
- `plangraph:SUBQ-SAVANT-EVALUATED-KEEP-OR-DROP-AFTER-FREE-PERIOD` also edits `catalog/ai-registry.json`; it goes after this item.
- `docs/writer-feeder.md` is added here because the committed docs-map rule maps `rust/plangraph-cli/src/feeder/quota/booked.rs` to it; the new feeder test has its own docs-map fragment to the same document.
- `docs/placement-rules.md` is added here because `rust/worker-core/src/lib.rs` is mapped to it in `docs-map.d/1ed4f760c3acad1cd813561c779a4237691b18f6590c9d91eebcbde68593b166.map`.

Decisions (nothing waits for the owner):

- D5. B5 covers the Rust paths only: the Rust planner (`route_planner.rs`), the Rust launch builder (`launch.rs`), the receiving launch, the feeder and the review route. The Python readers that remain are named here with the follow-up that retires each. This item changes none of them (D-7207). Readers: `src/plangraph/routing_support/liveness.py::require_available` (called at `src/plangraph/spawner/launch_spec.py:243`), `src/plangraph/routing_support/quota_snapshots.py` (users: `src/plangraph/planner/routing.py:634`, `src/plangraph/routing_support/leg_state.py:748` and `:799`, `src/plangraph/routing_support/leg_state_flag.py:25`, `src/plangraph/spawner/gateway_witness.py:192`, `src/plangraph/keeper/quota_alarms.py:26`). Retiring item for every one of them: the follow-up Keeper item `plangraph:USAGE-LIMIT-PYTHON-READERS-RETIRED`, which the writer of this item files in the same landing with that list and the Rust replacement of each (the Python-port rule); until it lands they stay in service and are not covered by this item's acceptance.
- D6. The age recheck at launch sits in the shared receiving function `rust/pg-spawnd/src/runs.rs::Runs::start_prepared`, which both the ordinary launch (`runs.rs:121`) and the split review (`rust/pg-spawnd/src/review_part_launch.rs:53`) call. `spawn.rs` is not edited for it.

- D1. The old OpenCode concurrency cap is removed from the catalog unless a current reproducible measurement with a `measured_at` and a probe source is added in the same change.
- D2. When a configured probe returns no valid result, the owner's existing unknown disposition applies with the stale value excluded and a named reason.
- D3. An observation with no measurement time in its source row is undated, hence unknown. No reader assigns the read time.
- D4. A feeder booking counts only while its own measurement time is within the maximum age, even when its reset time lies in the future. An older booking is unknown and is not a quota refusal.

## State and ownership

Every limit observation carries measured_at in UTC, stable source identity, scope, value and expiry/reset where available. Never synthesize freshness from a read, replay or future reset. Missing, future, malformed and expired observations become unknown. Preserve historical rows for diagnosis. The effective reader requests a probe through the existing owner once per scoped refresh and uses only a new valid result. A missing probe or failed request preserves unknown and a named reason. Never convert unknown to observed capacity. The shared predicate lives in `rust/worker-core/src/usage_evidence.rs`.

## Call paths

- E1. Leg-state and quota ingress through the shared predicate `rust/worker-core/src/usage_evidence.rs`, called by the native review route (`rust/pg-spawnd/src/review_route.rs`) and by the Rust planner `rust/pg-spawnd/src/route_planner.rs` and launch builder `rust/pg-spawnd/src/launch.rs` that plangraph:PLACEMENT-R11-ROUTING-PORT adds. Both are in this item's write set and land after R11. Stale input asks the existing probe owner once and applies D2.
- E2. Admission at the real boundaries, not the health sampler. Review admission `rust/pg-spawnd/src/seat_admission.rs::admit_review_route` and fixed-seat reservation `seat_admission.rs::reserve_now`, and the shared receiving function `Runs::start_prepared` in `rust/pg-spawnd/src/runs.rs` (D6), which the ordinary launch and the split review both call with a saved plan. Each rechecks the evidence age at that moment, because a saved plan skips the route selector and its evidence may have aged. `rust/pg-spawnd/src/placement_admission.rs` (health sampling) is read only.
- E3. The native feeder decision: apply the age rule in `rust/plangraph-cli/src/feeder/quota/booked.rs` before the bookings are aggregated into a booked-until time, so `rust/plangraph-cli/src/feeder/runtime.rs` no longer turns an old booking with a future reset into a quota refusal. `feeder/quota.rs` and `feeder/mod.rs` validate the configurable maximum age (at most six hours).
- E4. The catalog check in the existing required Rust policy gate, `rust/pg-policy/src/catalog_limits.rs` called from `rust/pg-policy/src/lib.rs`: reject undated limits and dated limits older than their maximum with no valid probe source.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change, including `docs/placement-rules.md`.

## Reuse

Reuse `rust/plangraph-cli/src/feeder/quota.rs::stamp_ns` semantics, the quota-window identity and the current probe/fallthrough disposition. Keep legacy SQLite and publication schemas readable while migrating evidence and caller ownership.

## Tests

- X1. E1, changed. cargo target usage_evidence::usage_limits_reject_expired_future_and_undated_evidence. Asserts B1's observable result. The 7-hour regression, the exact six-hour boundary, a shorter configured limit and an undated row through the Rust launch decision.
- X2. E2, changed. cargo target usage_evidence::stale_capacity_probes_and_cannot_admit_or_exclude_on_old_value. Asserts B2's observable result. Route, receiving admission and seat paths each probe on a stale value and never admit or exclude on it.
- X3. E2, changed. cargo target usage_evidence::saved_plan_aged_before_admission_is_rechecked_at_reserve_and_receiving_launch. Asserts B2's observable result. A saved plan made with fresh evidence that ages past the limit before `reserve_now` and before the receiving launch is rechecked at both, for an ordinary launch and for a split-review plan started through `review_part_launch.rs`; each is refused as unknown with the named reason.
- X4. E3, changed. cargo target feeder_booking_age::stale_booking_with_future_reset_is_not_a_quota_refusal. Asserts B3's observable result. A seven-hour-old booking with a future reset gives no `provider_quota` refusal; a one-hour-old one still does.
- X5. E4, changed. cargo target catalog_limits::catalog_limits_require_dates_and_viable_probe_sources. Asserts B4's observable result. The protected policy command with planted new and expired entries.

The base policy accepts the catalog entry without a structured measurement date and has no end-to-end guard.

## Non-goals

Keep outage reasons separate from measured quota, and keep quota values scoped to the correct account, host or provider. No Python implementation changes in this slice (D-7207).

## Acceptance

Item outcome (card, unchanged): "Require fresh dated usage-limit and capacity measurements for routing, admission and seat decisions."

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Expired, future, malformed and undated limit evidence is unknown and never synthesized fresh. | X1 |
| B2 | E2 | Stale capacity probes and cannot admit or exclude, at review admission, fixed-seat reservation and receiving launch (ordinary and split review), including a saved plan that aged. | X2 X3 |
| B3 | E3 | An old feeder booking does not refuse on its future reset. | X4 |
| B4 | E4 | The catalog gate rejects undated and expired limits without a valid probe source. | X5 |
| B5 | E1 E2 | The deployed Rust consumers refuse 7-hour-old evidence and accept a valid recent measuring receipt; the Python readers listed in D5 are out of this row and carry their own follow-up. | judged: the deployed binary serves the Rust planner and launch decisions / a 7-hour-old observation gives unknown and a fresh receipt is used through the Rust planner, launch and receiving paths, and the D5 reader list is unchanged and tied to its follow-up item / the readback of those paths and the D5 list |

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test catalog_limits && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test usage_evidence && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test feeder_booking_age`. Confirm every test ID above appears in the suite's `-- --list` output.

## Open questions

- Q1. Remove or remeasure the old provider cap? Decided default D1: remove it unless a current reproducible measurement is added.
