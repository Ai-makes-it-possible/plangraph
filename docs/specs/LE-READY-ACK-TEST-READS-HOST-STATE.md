# LE-READY-ACK-TEST-READS-HOST-STATE

- plan_source. Operator-supplied item plangraph:LE-READY-ACK-TEST-READS-HOST-STATE in the spec-af-2 brief (priority 9, high review). SHA-256 cd07c24600871ca1d58272e94350b8cb4628060c7a66800230d4a18fa3d9b38b (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 568aa269195a4b262704943835a13f5f8337c197563a1928503de27b8c976d74
- tree SHA-256. a6be44d678ebde96fae45318b7e4136db04d276cbb2e396cd00d6f9cd7fe968c
- evidence_after_deploy. Retain the Rust fixture through cutover. The legacy proof remains a separate data-checkout deliverable until that test is retired or repaired.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Carry the ready-ack hard-cap regression into a watchdog test whose state is completely fixture-owned.

## Decision sources

The donor is `router/tests/test_ctx_watchdog_ready_ack.py::test_hard_cap_idle_prose_changes_only_status` at data commit `33476bb88a5d5bb095d8616c00db42127c67a91c`. The independent native ambient read is `context_watch/machine.rs::main`, which rebuilds the guard root through the process home and `card::guard_dir` even when the caller owns the rest of the resolved context. The environmental cause of the legacy failure at data revision `f8efd5d0` remains unverified. The native reproduction checks the independently confirmed guard read. `context_watch/decide.rs::decide` defines the hard-cap action. The fleet_launch_parity fixture uses a custom harness.

## State and ownership

Resolve the guard root in `restart/cli.rs::main` once with the existing environment precedence and carry it through `lifecycle::Ctx`. Initialize it in the lifecycle test builder. Extract the construction of `Watch` into a crate-visible function in `machine.rs` used by the production command and the harnessed watchdog unit test. Given a Ctx with explicit fixture state and guard roots, it must read the guard root from Ctx. Assert the constructed Watch resolves each root before running the pass. The current ambient guard lookup fails that assertion when supplied an explicitly different root regardless of HOME, XDG_STATE_HOME or AUTOOS_CTX_STATE.

Use `Site` and `Fleet` fixtures: fixed clock and live non-router background role with a complete launch spec, tokens at the hard cap, a hard warning one hour old and no actionable ready handoff. Drive the real pass with idle 31, 36 and 41 minutes. The action remains `Alert`, reason code `idle-no-marker`, and the report names the current idle minutes. There is one external alert for this reason over the three passes, with no recycle. Give the decoy guard root a ready marker at the same ID so selecting it would choose Recycle. Compare against an empty decoy. Verify dry-run makes no writes and use the same fixture paths for HOME, XDG_STATE_HOME and ROUTING_STATE_DIR in any subprocess control.

## Call paths

- E1. `context_watch::pass` → `decide::decide` through the injected `WatchHost` and fixture paths.

## Reuse

Use the existing `Site` and `Fleet` test doubles in `context_watch/tests.rs` and the production Watch constructor.

## Tests

- X1. E1, changed. cargo target pg_spawnd::session::restart::context_watch::tests::ready_ack_hard_cap_status_uses_the_watchdog_fixture_only. Asserts B1's result. Drive the constructor and watchdog pass in the pg-spawnd library harness. Require the alert and the minute-specific reason in both ambient-state controls.

## Non-goals

Production thresholds and result text follow the existing command contract.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The Rust parity test only reads its fixture and reports the expected idle status. | X1 |

## Proposed follow-up items

Track the remaining data-checkout proof with DATA-NO-CODE-S3-SESSION-LIFECYCLE. Its cutover carries the legacy status and delivery parity and removes the Python test after readback. A direct Python repair before cutover requires owner authorization under the freeze.

The card's check command passes.
