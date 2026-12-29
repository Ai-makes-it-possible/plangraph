# LE-READY-ACK-TEST-READS-HOST-STATE

- plan_source. Operator-supplied item plangraph:LE-READY-ACK-TEST-READS-HOST-STATE in the spec-af-2 brief (priority 9, high review). SHA-256 cd07c24600871ca1d58272e94350b8cb4628060c7a66800230d4a18fa3d9b38b (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 8a1a8dd08c2f405cee1d9b4d998e45ee97046b639955653d9ef0622ea7d75858
- tree SHA-256. fe6b7045e24e191b7d1cdb59fb58e841500beffc5e78e36e0ab8d239b80c7082
- evidence_after_deploy. With the data watchdog still active, confirm the reported legacy test passes on the affected fleet and CI with both empty and populated ambient state. Retain the equivalent Rust fixture test through cutover.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Carry the ready-ack hard-cap regression into a watchdog test whose state is completely fixture-owned.

## Decision sources

The incident names a data-repository test absent from this checkout. `rust/pg-spawnd/src/session/restart/context_watch/decide.rs::decide` uses `WatchHost::idle_s` and the ready marker, and `context_watch/machine.rs::main` resolves production paths. The pinned Rust fixture lives in `context_watch/tests.rs`.

## State and ownership

Use the original test and source from the data checkout as the parity baseline when assigned. In Rust, pass the resolved guard root through the existing lifecycle context alongside the resolved state path. Exercise the production command boundary with conflicting ambient and fixture roots. Drive the real watchdog pass with a fixed session roster, constant clock, fixture idle duration of 31 minutes, fixture warning and no fresh ready marker. Run the subprocess with fixture HOME, XDG_STATE_HOME, and ROUTING_STATE_DIR, and an independently seeded decoy root. Assert fixture selection readback and identical outcomes with an empty and a populated decoy. Status reports the idle reason while action remains unchanged. Keep the source locator and expected decisions in the case.

## Call paths

- E1. `context_watch::pass` → `decide::decide` through the injected `WatchHost` and fixture paths.

## Reuse

Use the existing `Site` and `Fleet` test doubles and Rust session-lifecycle integration fixture.

## Tests

- X1. E1, changed. cargo target fleet_launch::watchdog::ready_ack_hard_cap_status_uses_the_watchdog_fixture_only. Asserts B1's result. Reproduce the 31-minute reason and unchanged action in both ambient-state controls. Record the same case at the pure decision boundary.

## Non-goals

Production thresholds and result text follow the existing command contract.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The Rust parity test only reads its fixture and reports the expected idle status. | X1 |

## Proposed follow-up items

Propose READY-ACK-LEGACY-FIXTURE-ISOLATION for the paired data-checkout test while it is still authoritative. Reproduce the failing node, identify the ambient read, and verify empty/populated state on every target. If fixing that legacy test requires editing frozen Python, obtain the scoped owner allowance or retire it with the Rust watchdog cutover after parity.

The card's check command passes.
