# SPAWNER-PACKAGE-SESSIONS

- plan_source. sb1 item contract from the attended batch order, operator order of 2026-11-13 and unmerged prototype 4412b3eda. SHA-256 eac936b0dada00094001b822483c099f144e83f7f59ac6830d79e39918e42af3
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. fda1a8da84823f4a6cbfc2f9ae10bb7b572680852aa84c645131875bcb918950
- tree SHA-256. 8bedce5dc413d14c7ad3ad372fab34edca154aa13ad213ec976a5963dc525997
- evidence_after_deploy. Run one authorized claimed package on each transport, verify both durable run IDs and inspect the roster and initial prompt receipts in ps.

## Objective

Launch claimed long-lived Codex packages on Linux and native Windows through a single daemon request.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-PACKAGE-SESSIONS — Launch claimed long-lived Codex packages on Linux and native Windows through a single daemon request. operator order of 2026-11-13 and unmerged prototype 4412b3eda

- D1. Use the contract fields `host`, `base_ref`, `branch`, `keys`, `extra_text`, `model` and `effort`. Read fresh keeper key ownership evidence and pin a resolved commit before preparing the worktree. Refuse missing, duplicate, stale or differently held keys before any launch side effect. `rust/pg-spawnd/src/lane_keeper.rs::admit` already checks live keeper data for writer lane authority.
- D2. Linux uses the herdr workspace/session transport and native Windows uses an owned scheduled task that survives interactive or SSH disconnect. Prove checkout branch/base, Codex launch settings and session identity, and deliver the composed package prompt once. The operator's November package profile specifies GPT-6.2 Sol high, approval never and the configured sandbox on those worker profiles.
- D3. Treat the prototype's package receipt as a migration reference. Store one normal daemon run identity and native session/launcher handle, resolved head, exact key roster and owner host; `rust/pg-spawnd/src/records_ps.rs::list` projects it across the fleet.

## State and ownership

Reserve one request identity before host preparation. Bind branch, key roster, closed-over prompt digest and daemon ownership. On refusals and dry runs do not create a worktree, workspace or task. On failure clean up only resources owned by that attempt; if transport outcome is ambiguous, inspect the saved host-side handle before retry. Persist ownership and enough startup state to resume reconcile without launching twice.

## Call paths

- E1. `rust/pg-spawnd/src/tools.rs::dispatch` accepts the typed package contract and `rust/pg-spawnd/src/cli.rs::run` exposes the approved CLI front.
- E2. `rust/pg-spawnd/src/session/request.rs::launch` and `rust/pg-spawnd/src/session/remote.rs::launch` provide session and host forwarding primitives. Adapt the Linux/Windows path in the new Rust package transport and publish to normal owner records.
- E3. `rust/pg-spawnd/src/records_ps.rs::list` shows the package while active and after a host reconnect.

## Reuse

- R1. Reuse keeper transport and claim lookup from `rust/pg-spawnd/src/lane_keeper.rs`, configured transport from `rust/pg-spawnd/src/host_policy.rs`, and owner record publication and session identity from `rust/pg-spawnd/src/session/storage.rs`.

## Tests

- X1. E1, changed. cargo target pg-spawnd::package::tests::package_sessions_launch_one_call_per_platform. Asserts B1's typed contract and stale-key checks.
- X2. E2, changed. cargo target pg-spawnd::package::tests::package_sessions_take_ownership_once. Asserts B2's detach and retry checks.
- X3. E3, changed. cargo target pg-spawnd::package::tests::package_sessions_visible_in_fleet_ps. Asserts B3's record projection checks.

## Non-goals

- N1. No new shell or PowerShell source. Keep Windows-only task lifetime and Linux-only workspace details inside the daemon transport. Keep key claiming and deployment outside this slice.

## Open questions

- Which public package trigger applies after the CLI-only order? Options are a CLI command with an internal RPC shape or restored project MCP by explicit operator decision. Default is the CLI with fixture coverage for the supplied MCP request.
- Which approved launch profile takes precedence now? Options are the November high-effort package profile or the later general writer medium profile. Default is the package-specific profile when the host registry confirms it; otherwise require the driver to select one.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The complete request for each host transport drives a fake claimed package and a stale key refuses before host preparation. | X1 |
| B2 | E2 | Fake disconnect before acknowledgement does not relaunch; task/workspace survives submitter disconnect and ownership can be read back. | X2 |
| B3 | E3 | A package appears in normal ps output on both the owner and other fixture host. | X3 |
