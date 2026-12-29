# DATA-NO-CODE-S3-SESSION-LIFECYCLE

- plan_source. Operator-supplied item plangraph:DATA-NO-CODE-S3-SESSION-LIFECYCLE in the spec-af-2 brief (priority 9, high review). SHA-256 b23447de0a0a1a42801dadbb02e667ccc88e9b606b947f0fa65cb685f092b6cb (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 8e35132936af7a97fb6d3813cbabbdc164045d1715a7cf591dc7518c5e144de0
- tree SHA-256. 33f3fa3bcb7c7774284dc9463a2d597c23a083d7713d627953906547f0d08d0e
- evidence_after_deploy. Before activation, compare old and Rust decisions on identical captured rosters and state with writes disabled. After authorized staged activation, confirm the same command name resolves to Rust on each target and publish paired revision and removal proof.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Complete the ctx-watchdog port as the first session-lifecycle cutover using the existing Rust watchdog.

## Decision sources

`9d57c71c2` added the Rust watchdog. `rust/pg-spawnd/src/session/restart/context_watch/compare_tests.rs::the_port_decides_what_the_python_pass_decided_for_the_same_roster` proves eight fixture decisions. `deploy/ctx-watchdog/ctx-watchdog.service.in` still runs the data-checkout watchdog. The operator requires legacy source and test parity before any activation.

## State and ownership

The deploy manifest installs the Rust `ctx-watchdog` binary under the existing command name. Its entry point delegates to the existing lifecycle CLI and is backed by `context_watch::pass`, including the old flag and output contract. Use one installed timer and preserve current state, lock, quota pause, policies and cadence. Compare action, target and reason from the two versions over the same immutable observations before any live change. The already installed Rust binary is the rollback boundary for later updates. For the first cutover, retain the old command until readback succeeds. Then remove the legacy watchdog and its ported tests in the paired data-repository slice. Inventory legacy source and tests in that checkout before implementing any parity gaps.

## Call paths

- E1. `rust/pg-spawnd/src/session/restart/cli.rs::main` → `context_watch::pass`, activated through the deploy manifest and existing watchdog unit.

## Reuse

Use the existing `WatchHost` seam, recorded parity test, and deploy manifest installer. Keep the `ready_ack` fixture repair tracked by LE-READY-ACK-TEST-READS-HOST-STATE.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target session_lifecycle::installed_ctx_watchdog_uses_the_native_pass_and_preserves_dry_run. Asserts B1's result. Through the legacy command name, exercise matching action, reason, report, exit code and no writes in dry-run. Carry each legacy test case into Rust with a source ID.

## Non-goals

This slice activates only ctx-watchdog and its watchdog unit.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The existing command invokes the Rust watchdog with parity and an explicit safe cutover. | X1 |

## Proposed follow-up items

Propose DATA-SESSION-FLEET-LAUNCH-CUTOVER for the existing fleet launch Rust entry and required shadow comparison. Propose one parity and cutover item per remaining command for role_relaunch, ctx-cap-check, routerctl, fleet-poll and inbox-move. Discover further commands from the legacy inventory and give each an explicit port or retirement disposition.

The card's check command passes.
