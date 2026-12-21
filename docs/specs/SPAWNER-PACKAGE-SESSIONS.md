# SPAWNER-PACKAGE-SESSIONS

- plan_source. sb1 item contract from the attended batch order, operator order of 2026-11-13 and unmerged prototype 4412b3eda. SHA-256 eac936b0dada00094001b822483c099f144e83f7f59ac6830d79e39918e42af3
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 2c93d3527265e4cfca36565dd1ed0c57c8d68627b005d9460737a9b4b4eb7943
- tree SHA-256. 914b26c63fda1a55b486a2377db1039c1a5e076a1888324d7a5a7dbed96b7ab7
- evidence_after_deploy. Run one authorized claimed package on each transport, verify both durable run IDs and inspect the roster and initial prompt receipts in ps.

## Objective

Launch claimed long-lived Codex packages on Linux and native Windows through a single daemon request.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-PACKAGE-SESSIONS — Launch claimed long-lived Codex packages on Linux and native Windows through a single daemon request. operator order of 2026-11-13 and unmerged prototype 4412b3eda

- D1. Use `host`, `base_ref`, `branch`, `keys`, `extra_text`, `model` and `effort`. Add a strict claim read in `rust/pg-spawnd/src/lane_keeper.rs` using its existing private fetch/parse helpers. Require a fresh Keeper response with `state` claimed, `claimed_by` equal to the verified claimant, and unexpired `lease_until` for each key (`src/plangraph/keeper/store_read.py:207–208`), and refuse unset transport configuration. `lane_keeper::admit` only checks work lanes and retains its existing scope. Pin the resolved base commit before creating a worktree.
- D2. Linux uses the herdr workspace/session transport and native Windows uses an owned scheduled task that survives interactive or SSH disconnect. Prove checkout branch/base, Codex launch settings and session identity, and deliver the composed package prompt once. The operator's November package profile specifies GPT-6.2 Sol high, approval never and the configured sandbox on those worker profiles.
- D3. Treat the prototype's package receipt as a migration reference. Store one normal daemon run identity and native session/launcher handle, resolved head, exact key roster and owner host; `rust/pg-spawnd/src/records_ps.rs::list` projects it across the fleet.

## State and ownership

Reserve one request identity before host preparation. Bind branch, key roster, closed-over prompt digest and daemon ownership. On refusals and dry runs do not create a worktree, workspace or task. On failure clean up only resources owned by that attempt; if transport outcome is ambiguous, inspect the saved host-side handle before retry. Persist ownership and enough startup state to resume reconcile without launching twice.

## Call paths

- E1. The installed CLI at `rust/pg-spawnd/src/cli.rs` sends a typed internal package launch to the daemon's existing local transport. Reuse the package handler from an isolated MCP compatibility replay only after approval. Leave the advertised fixture unchanged because `tests/test_spawnd_tools_fixture.py:16–18` compares it with frozen Python metadata.
- E2. Put the transport boundary in the new cross-platform `package_transport.rs` compiled by the binary. Use one typed remote request and response path with `rust/worker-core/src/host_command.rs::ssh` and host-registry addresses. Gate the herdr workspace implementation to Linux and the scheduled-task implementation to native Windows. Linux-only `pg_spawnd::session` and `external_run` stay gated in `rust/pg-spawnd/src/lib.rs:9–21`.
- E3. `rust/pg-spawnd/src/records_ps.rs::list` shows the package while active and after a host reconnect.

## Reuse

- R1. Reuse the transport internals of `rust/pg-spawnd/src/lane_keeper.rs::show` inside a strict package claim function. `rust/pg-spawnd/src/host_policy.rs` supplies configuration only. Use `rust/worker-core/src/run/record.rs::RunRecord` and `run/lifecycle.rs::publish` for the daemon run record on both platforms. Linux session storage only describes the separate fleet-launch ledger.

## Documentation

Mapped documentation updates cover the affected behavior in `docs/native-writer-progress-admission.md`.

Create the listed one-rule fragments using the exact source path as the pattern. Map `rust/pg-spawnd/src/package.rs` to `docs/spawner-sessions.md`. Map `rust/pg-spawnd/src/package_tests.rs` to `docs/spawner-sessions.md`. Map `rust/pg-spawnd/src/package_transport.rs` to `docs/spawner-sessions.md`.

Document the package CLI and its two transport cases in `docs/spawner-sessions.md` and link its capability row there. Document its owner row in `docs/spawner-ps.md`. Run the fake launch and ownership checks on Linux and native Windows in their normal package test jobs.

Before dispatch, replace each docs-map placeholder in the card and tree with the canonical fragment path derived from the mapped source pattern by SHA-256. Recompute both spec digests after expansion. The placeholder identifies one fragment.

## Tests

- X1. E1, changed. cargo target pg-spawnd::package::tests::package_sessions_launch_one_call_per_platform. Asserts B1's typed contract and stale-key checks. Test files: `rust/pg-spawnd/src/package_tests.rs` (new).
- X2. E2, changed. cargo target pg-spawnd::package::tests::package_sessions_take_ownership_once. Asserts B2's detach and retry checks. Test files: `rust/pg-spawnd/src/package_tests.rs` (new).
- X3. E3, changed. cargo target pg-spawnd::package::tests::package_sessions_visible_in_fleet_ps. Asserts B3's record projection checks. Test files: `rust/pg-spawnd/src/package_tests.rs` (new).

- X4. E2, changed. cargo target pg-spawnd::package::tests::package_sessions_rejects_inconclusive_claims. Asserts B2's claim and transport side-effect boundary. Test files: `rust/pg-spawnd/src/package_tests.rs` (new).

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
| B2 | E2 | Fake disconnect before acknowledgement never relaunches. Task/workspace survives and ownership can be read back. Missing, stale or mismatched claimant evidence creates no worktree or process. | X2 X4 |
| B3 | E3 | A package appears in normal ps output on both the owner and other fixture host. | X3 |
