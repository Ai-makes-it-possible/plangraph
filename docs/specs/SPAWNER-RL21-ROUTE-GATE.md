# SPAWNER-RL21-ROUTE-GATE

- plan_source. sb1 item contract from the attended batch order, D-3676, D-1442 and reliability design rev 3.10 sections 4.3, 4.4, 5 and 7.1–7.3. SHA-256 a2a6eb3a2b9cfe0f09bb22691a58075cf58cf51cfe689a61dd402e00155704c6
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 7e30811831f16098743c11d793193d895c8bff4942068a587f9d1dbb12449599
- tree SHA-256. a8da19c5b4e15e4f516ba528ef3f9fd3c88f4e008f8c4e7b0098c9bdd19391bd
- evidence_after_deploy. Run C4 with three approved starts on one route, a two-daemon race and overlapping half-open probes; save the results and obtain GO on the exact reviewed SHA.

## Objective

Enforce the route launch gap and single-flight HALF_OPEN probes at daemon admission.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RL21-ROUTE-GATE — Enforce the route launch gap and single-flight HALF_OPEN probes at daemon admission. D-3676, D-1442 and reliability design rev 3.10 sections 4.3, 4.4, 5 and 7.1–7.3

The inspected design is `spawner-reliability-design.md`, rev 3.10 in the November 2 proposal directory of the decision repository.

- D1. Read policy per route, with a route-level minimum launch gap and route breaker reset independent of the leg's probe state. Use the fold's latest `until` as an absolute reset (invariant 16); report `wait_s = reset - now` for an active reset. A healthy sibling obeys the launch gap and can start while a probe remains in flight.
- D2. Key the slot by `(route_key, leg_key)` under the shared owner state and publish it in the same transaction as the launch reservation. Use process start identity and group evidence when binding to the attempt. Reclaim an abandoned bound slot only after reconciliation settles ownership; reconcile off disables stale reclaim (invariant 10). See `rust/pg-spawnd/src/reconcile_serve.rs::configured`.
- D3. A review-only leg or family cannot admit an implement request. Check the selected leg's role and family from the trusted planner's serialized Leg rows (`src/plangraph/planner/legs.py::Leg` and `routing.py::SpawnPlan::to_dict`). Resolve named ids/aliases and role strictly through `leg_ref.rs::resolve_leg` over the catalog's roles independently of the off/warn reference switch, then require a matching eligible family from the admitted plan. Inconsistent or missing role evidence refuses implement before reservation.
- D4. Use the shared raw switch lookup planned by RL18a. Read `PLANGRAPH_RELIABILITY_ROUTE_GATE` before scalar or per-role `route_gate` in `reliability.json`; absent or invalid is off, shadow observes without holding slots, and on enforces. Land the shared helper from RL18a before this slice, then C4, green CI, D-1442 review and router GO before on. Health enforcement stays off until this gate is on. RL22 owns durable tickets.

## State and ownership

Use one cross-process lock per route for the gap and slot transaction. A refusal, dry run or cancellation before launch leaves no slot. A failed process start releases its reservation; success transfers it to the persisted attempt and normal terminal cleanup releases it. On a crash, inspect publisher and process identity under the same lock and follow RL29 reconciliation before releasing a leaked slot. A blocked probe receives a typed availability answer so the existing planner can wait or reroute. Keep all timestamps in the gate's injected clock domain.

## Call paths

- E1. `rust/pg-spawnd/src/runs.rs::Runs::start_prepared` supplies selected route, leg and role for initial launch, including review parts/seats.
- E2. Add an opt-in worker-core `AttemptAdmission` seam with a default pass-through. Its typed input is trusted route/leg identity, admitted role and attempt id. Supply it through a new supervisor start path, retaining the same handle across replacement specs and keeping `RunSpec` unchanged. The daemon implementation calls `Gate::admit`, and the monitor invokes it before each launcher call. Bind the returned per-attempt guard on process start, release on failed start or terminal cleanup, and report typed wait/refusal to Rust dispatch. Keep the ordinary run-level permit across attempts.
- E3. `rust/pg-spawnd/src/reconcile_serve.rs::configured` integrates slot settlement with RL29 startup ownership.

## Reuse

- R1. Use `rust/worker-core/src/run/supervise.rs::Admission` and `Permit` as the ownership model for the new per-attempt seam. Reuse `lockfile.rs::try_lock`, `run/slot_bind.rs`, `health_until.rs::fold_with_provider` and reconciled process identity. RL23 canaries call the daemon implementation using the same route key as the evidence row.

## Documentation

Mapped documentation updates cover the affected behavior in `docs/routing.md`.

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-spawnd/src/route_gate.rs` to `docs/spawner-reliability.md`.

Register route gap and probe admission in `capabilities.toml` against its section in `docs/spawner-reliability.md`.

Before dispatch, replace each docs-map placeholder in the card and tree with the canonical fragment path derived from the mapped source pattern by SHA-256. Recompute both spec digests after expansion. The placeholder identifies one fragment.

## Tests

- X1. E1, changed. cargo target pg-spawnd::route_gate::rl21_daemons_share_gap_and_probe_slot. Asserts B1's race, sibling and role checks. Test files: `rust/pg-spawnd/src/route_gate.rs` (new).
- X2. E2, changed. cargo target pg-spawnd::route_gate::rl21_attempts_respect_gap_and_latest_reset. Asserts B2's deadline checks. Test files: `rust/pg-spawnd/src/route_gate.rs` (new).
- X3. E3, changed. cargo target pg-spawnd::route_gate::rl21_reclaim_follows_reconcile. Asserts B3's recovery checks. Test files: `rust/pg-spawnd/src/route_gate.rs` (new).

- X4. E2, changed. cargo target pg_worker_core::run::supervise_tests::rl21_attempt_permit_is_reacquired_on_replacement. Asserts B2's monitor/launcher boundary and guard lifetime. Test files: `rust/worker-core/src/run/supervise_tests.rs` (changed).

## Non-goals

- N1. Persistent queue tickets, health-fold changes and new canary scheduling belong to their own slices.

## Open questions

- What minimum gap applies without a per-route override? Options are the reviewed P-R3 defaults or require a complete configured gap table. Default is to require the approved table before activation if the values cannot be recovered.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Two real daemon processes racing one HALF_OPEN leg admit one; another healthy leg on the same route admits after the configured gap; implement-to-review-family is refused. | X1 |
| B2 | E2 | Replacements reacquire a route permit before launch while keeping the original run permit. Captured waits use the latest reset. Cancellation or a failed process start releases the attempt reservation. | X2 X4 |
| B3 | E3 | A dead or recycled PID slot is retained with reconcile off and released only after owner settlement with it on. | X3 |
| I4 | E1 | The HIGH slice passes fmt, clippy with warnings denied, tests and C4 before switch on. | judged: release evidence / two non-writer families and the judge accept and router GO names the tested SHA / CI, ACCEPTs, C4 receipts and GO |
