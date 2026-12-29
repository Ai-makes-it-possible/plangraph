# DATA-NO-CODE-S3-SESSION-LIFECYCLE

- plan_source. Operator-supplied item plangraph:DATA-NO-CODE-S3-SESSION-LIFECYCLE in the spec-af-2 brief (priority 9, high review). SHA-256 b23447de0a0a1a42801dadbb02e667ccc88e9b606b947f0fa65cb685f092b6cb (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 829e409c57c65da7103f4fb7e5ad156207bfd42ce9f5501f9f42a8d63e2ee48c
- tree SHA-256. e5641365fdaca906e53f3bcf9b3cf613faa3b13c6692ca889beb39ac0c1b47e9
- evidence_after_deploy. In an authorized shadow pass, run the installed native command with the same captured roster and policy as the deployed watchdog. Record native action, reason and exit without applying changes.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Expose and verify the legacy watchdog command name as a Rust shadow entry point.

## Decision sources

9d57c71c2 added the native watchdog and context_watch/compare_tests.rs records eight known parity cases. pg-spawnd's main dispatches session-lifecycle context-watchdog to restart/cli.rs::main with the existing ops resolver. The lifecycle CLI uses current_exe to locate its own session launcher.

## State and ownership

Ship a ctx-watchdog binary in pg-spawnd’s host-binaries inventory and install at the same per-user bin location as the existing pg-spawnd row. Use the same all-host deployment selector as the ctx-watchdog unit. The entry point executes only on Linux and returns a platform refusal elsewhere. Resolve the installed pg-spawnd by absolute sibling path and exec it with session-lifecycle context-watchdog. Preserve stdio, environment and exit status. Accept zero arguments for the existing dry-run path and reject apply in the shadow wrapper. The existing lifecycle command remains the owner of ops resolution, policy, state reads and watchdog decisions. A missing sibling fails before reading or changing any service state.

## Call paths

- E1. ctx-watchdog → sibling pg-spawnd session-lifecycle context-watchdog → restart/cli.rs::main → context_watch::machine::main.

## Reuse

Review: rejected, moving bootstrap tests belongs to the installer cutover. tests/test_bootstrap_ctx_watchdog.py invokes deploy/bootstrap.sh::install_ctx_watchdog and asserts its router ExecStart and Python config diagnostics. This slice keeps that installer and its unit, and the restricted PATH test still drives the same entry point. The cutover item must delete the Python test and port its config safety, rollback and dry-run cases into setup_contract.rs before switching the unit. Map the new executable source to docs/watchdog-migration.md.

## Tests

- X1. E1, changed. cargo target pg-spawnd::session_lifecycle::native_watchdog_shadow_uses_the_installed_sibling_and_never_applies. Asserts B1's result. Install the two built binaries in a fixture directory and use the existing ops and state fixture paths. Compare zero-argument status, action and reason with a direct lifecycle invocation. Assert apply refusal, no state change from the shadow run, and a clear missing-sibling failure.

## Non-goals

Full donor parity, installer conversion, live activation, donor deletion and the other session lifecycle commands follow separately.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The new command reaches the existing Rust watchdog's dry run and is safe to use alongside the current service. | X1 |
