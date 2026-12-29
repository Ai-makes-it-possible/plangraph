# DATA-NO-CODE-S3-SESSION-LIFECYCLE

- plan_source. Operator-supplied item plangraph:DATA-NO-CODE-S3-SESSION-LIFECYCLE in the spec-af-2 brief (priority 9, high review). SHA-256 b23447de0a0a1a42801dadbb02e667ccc88e9b606b947f0fa65cb685f092b6cb (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 8a45275f13353d52f09878a38d3ec49c7fcd304dfa61bbc0a46cdbcdfdc2b948
- tree SHA-256. 1231044db279ee2921742f2db679dde04cad20212d79d7d71763eb9df9347449
- evidence_after_deploy. Before activation, compare old and Rust decisions on identical captured rosters and state with writes disabled. After authorized staged activation, confirm the same command name resolves to Rust on each target and publish paired revision and removal proof.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Complete the ctx-watchdog port as the first session-lifecycle cutover using the existing Rust watchdog.

## Decision sources

`9d57c71c2` added the Rust watchdog. The eight cases in `context_watch/compare_tests.rs::the_port_decides_what_the_python_pass_decided_for_the_same_roster` are the starting parity ledger. Read the donor at data commit `33476bb88a5d5bb095d8616c00db42127c67a91c`, `router/bin/ctx-watchdog` and all tracked `router/tests/test_ctx_watchdog*.py` at that commit, including the helpers those tests import. Record source file, test name and equivalent Rust assertion in the parity ledger before activation. The live unit template and `deploy/bootstrap.sh::install_ctx_watchdog` still select the data-checkout executable.

## State and ownership

Build the Linux `ctx-watchdog` Rust binary as a thin entry point to the lifecycle CLI. Add the existing user-bin install path to its deployment manifest entry. The bootstrap delegate requires the installed plangraph and watchdog binaries, and reports either missing binary before changing units. Preserve no-argument dry run and `--apply`, timer cadence, policy and state paths, the lock, quota pause and the Rust `watch-stalled` pre-step. Close gaps in the listed watchdog modules. The legacy status, deduplication, retries, lock and recovery cases must have passing Rust assertions before cutover.

Install the new executable atomically at the deployment inventory's user bin path `%h/.local/bin/ctx-watchdog` while the service still invokes `<router checkout>/router/bin/ctx-watchdog`. Run a read-only shadow comparison of action, reason, target and exit on identical observations. Keep one apply timer. Move the whole installer body from `bootstrap.sh::install_ctx_watchdog` to a Rust `plangraph setup apply --component ctx-watchdog` entry. The existing shell function delegates to it after the existing skip and platform tests. Delete the superseded embedded watchdog Python blocks and their unused helper in full. Rust renders both templates in the configured user unit directory, using the native executable for ExecStart. Render the existing checkout’s ops directory as the unit’s `PLANGRAPH_FLEET_OPS` and call `watch-stalled` with no options. Both commands then resolve policy via `host_policy::session_ops_dir`. In `restart/cli.rs::main`, an explicit `--watchdog` derives the ops directory from the command’s location. Preserve bootstrap dry-run and use the existing render, atomic install and bounded subprocess helpers.

After authorization, take a backup of the installed unit files, stop the timer and let any active apply exit. Atomically replace the rendered units, reload, verify systemd’s expanded ExecStart names the native watchdog, ExecStartPre names the installed pg-spawnd and both use the same configured ops directory, run the installed binary with zero arguments and a 60-second limit, then enable the same timer and read back its enabled state and first successful service result. Restore the backed-up units and timer state on failure. Retain the pinned data executable throughout rollout and readback. In the companion data change delete the donor executable and its dedicated tests after all target hosts pass readback. Retain fixture helpers used by other tests.

## Call paths

- E1. `rust/pg-spawnd/src/session/restart/cli.rs::main` → `context_watch::pass`, activated through `bootstrap.sh::install_ctx_watchdog`, the Rust setup component and the single watchdog unit.

## Reuse

Use the existing `WatchHost` seam, recorded parity test, and deploy manifest installer. Keep the `ready_ack` fixture repair tracked by LE-READY-ACK-TEST-READS-HOST-STATE.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target session_lifecycle::installed_ctx_watchdog_uses_the_native_pass_and_preserves_dry_run. Asserts B1's result. Through the legacy command name, exercise matching action, reason, report, exit code and no writes in dry-run. Carry each legacy test case into Rust with a source ID.
- X2. E1, changed. cargo target setup_contract::ctx_watchdog_cutover_switches_only_after_native_health_readback. Asserts B1's result. With fake systemd and executables assert rendering, bounded dry run, restored units after failure, and successful switching with the donor still present.

## Non-goals

This slice activates only ctx-watchdog and its watchdog unit.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The existing command invokes the Rust watchdog with parity and an explicit safe cutover. | X1 X2 |

## Proposed follow-up items

Propose DATA-SESSION-FLEET-LAUNCH-CUTOVER for the existing fleet launch Rust entry and required shadow comparison. Propose one parity and cutover item per remaining command for role_relaunch, ctx-cap-check, routerctl, fleet-poll and inbox-move. Discover further commands from the legacy inventory and give each an explicit port or retirement disposition.

The card's check command passes.
