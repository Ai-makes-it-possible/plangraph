# SPAWNER-RL21-ROUTE-GATE

- plan_source. sb1 item contract from the attended batch order, D-3676, D-1442 and reliability design rev 3.10 sections 4.3, 4.4, 5 and 7.1–7.3. SHA-256 a2a6eb3a2b9cfe0f09bb22691a58075cf58cf51cfe689a61dd402e00155704c6
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. d36c38a6d9a067342e8fcac5e05ad28b75fa7752c3dac412537a6527896ff3d1
- tree SHA-256. 504dc5087ab7c543e90f59fd9758ce8872f3fd4f717eb730a8be06a87db3462e
- evidence_after_deploy. Run C4 with three approved starts on one route, a two-daemon race and overlapping half-open probes; save the results and obtain GO on the exact reviewed SHA.

## Objective

Enforce the route launch gap and single-flight HALF_OPEN probes at daemon admission.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-RL21-ROUTE-GATE — Enforce the route launch gap and single-flight HALF_OPEN probes at daemon admission. D-3676, D-1442 and reliability design rev 3.10 sections 4.3, 4.4, 5 and 7.1–7.3

The inspected design is `spawner-reliability-design.md`, rev 3.10 in the November 2 proposal directory of the decision repository. SHA-256 2f0745848f2581e59d3142349d034e8316de9f05d5003f58bc6fd7671aa3d486.

- D1. Read policy per route, with a route-level minimum launch gap and route breaker reset independent of the leg's probe state. Use the fold's latest `until` as an absolute reset (invariant 16); report `wait_s = reset - now` for an active reset. A healthy sibling obeys the launch gap and can start while a probe remains in flight.
- D2. Key the slot by `(route_key, leg_key)` under the shared owner state and publish it in the same transaction as the launch reservation. Use process start identity and group evidence when binding to the attempt. Reclaim an abandoned bound slot only after reconciliation settles ownership; reconcile off disables stale reclaim (invariant 10). See `rust/pg-spawnd/src/reconcile_serve.rs::configured`.
- D3. An implement request for a review-only family is a policy refusal before gating or reserving; the 11-03 incident establishes this invariant. Use trusted role and leg metadata resolved at `rust/pg-spawnd/src/leg_ref.rs::admit_ref`; caller-supplied family text has no authority.
- D4. Merge with switch off and rollback off. Activate after green CI, D-1442 review, C4 and router GO under D-825. RL18 health on depends on this gate. Preserve RL22 ownership of persistent availability tickets.

## State and ownership

Use one cross-process lock per route for the gap and slot transaction. A refusal, dry run or cancellation before launch leaves no slot. A failed process start releases its reservation; success transfers it to the persisted attempt and normal terminal cleanup releases it. On a crash, inspect publisher and process identity under the same lock and follow RL29 reconciliation before releasing a leaked slot. A blocked probe receives a typed availability answer so the existing planner can wait or reroute. Keep all timestamps in the gate's injected clock domain.

## Call paths

- E1. `rust/pg-spawnd/src/runs.rs::Runs::start_prepared` supplies selected route, leg and role for initial launch, including review parts/seats.
- E2. `rust/pg-spawnd/src/review_retry.rs` and `rust/worker-core/src/run/monitor.rs::monitor` must reacquire per attempt at the process-start boundary, including fallthrough. The canary uses the same exported `Gate::admit` when RL23 is wired.
- E3. `rust/pg-spawnd/src/reconcile_serve.rs::configured` integrates slot settlement with RL29 startup ownership.

## Reuse

- R1. Use `rust/worker-core/src/lockfile.rs::try_lock`, `rust/worker-core/src/run/slot_bind.rs`, `rust/worker-core/src/health_until.rs::fold_with_provider` and existing reconciliation process proof. Keep route key identical to evidence rows.

## Tests

- X1. E1, changed. cargo target pg-spawnd::route_gate::rl21_daemons_share_gap_and_probe_slot. Asserts B1's race, sibling and role checks.
- X2. E2, changed. cargo target pg-spawnd::route_gate::rl21_attempts_respect_gap_and_latest_reset. Asserts B2's deadline checks.
- X3. E3, changed. cargo target pg-spawnd::route_gate::rl21_reclaim_follows_reconcile. Asserts B3's recovery checks.

## Non-goals

- N1. Persistent queue tickets, health-fold changes and new canary scheduling belong to their own slices.

## Open questions

- What minimum gap applies without a per-route override? Options are the reviewed P-R3 defaults or require a complete configured gap table. Default is to require the approved table before activation if the values cannot be recovered.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Two real daemon processes racing one HALF_OPEN leg admit one; another healthy leg on the same route admits after the configured gap; implement-to-review-family is refused. | X1 |
| B2 | E2 | Retries honor per-route gap and the latest reset; the injected clock returns the exact wait. | X2 |
| B3 | E3 | A dead or recycled PID slot is retained with reconcile off and released only after owner settlement with it on. | X3 |
| I4 | E1 | The HIGH slice passes fmt, clippy with warnings denied, tests and C4 before switch on. | judged: release evidence / two non-writer families and the judge accept and router GO names the tested SHA / CI, ACCEPTs, C4 receipts and GO |
