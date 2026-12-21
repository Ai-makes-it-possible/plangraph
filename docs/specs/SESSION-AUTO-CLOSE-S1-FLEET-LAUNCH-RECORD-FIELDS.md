# SESSION-AUTO-CLOSE-S1-FLEET-LAUNCH-RECORD-FIELDS

- plan_source. Supplied keeper item plangraph:SESSION-AUTO-CLOSE-S1-FLEET-LAUNCH-RECORD-FIELDS, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 4127f16910a9fd53d71ea1024d0cc6a08b832a9949d59dbc407dc57c50506119
- tree SHA-256. a3a1be047d6fa9ac385594d74e5569f829f9f82d4df1a658914b2d35b4362adb
- evidence_after_deploy. Required. Obtain the routing grant and verify destination records and marker cadence before enabling S2.

## Objective

Publish complete launch-owned runtime identity and idle markers for Codex and OpenCode.

## Decision sources

D-6826 assigns launcher production and tool consumption. The data launcher passes metadata and requires a routing D-id. The pinned rust/pg-spawnd/src/session/external_run.rs::register writes a spawner run row before launch and tags it Claude. rust/pg-spawnd/src/session/storage.rs::publish writes the separate fleet launch record after identity resolution. The old brief calls register the launch-record writer. Use the existing publisher as that record’s owner.

## State and ownership

Publish lane, agent, agent-specific handle, pid, pid_start and per-session activity and turn-end paths together after the destination can resolve all required values. The runtime touches only the two marker files. Record marker paths scoped to the current launch. Build identity from the runtime child rather than the short-lived launcher. A failed or partial publication leaves the record ineligible for stop and yields an explicit error. Older records remain readable with existing validation.

## Call paths

- E1. Extend typed destination input and the destination fresh/respawn path in rust/pg-spawnd/src/session/mod.rs:384. Pass resolved fields to rust/pg-spawnd/src/session/storage.rs::publish and retain the run association through rust/pg-spawnd/src/session/external_run.rs::register. Forward typed arguments so the destination owns runtime paths and process facts. The external data repository’s router/bin/fleet-launch is the argument-only caller and belongs in its routing-approved change. Its path is relative to that separate repository. Place field validation and marker path binding in a narrow runtime-record module so the existing fleet entry only delegates.

## Reuse

Use rust/pg-spawnd/src/session/storage.rs::atomic_json and rust/pg-session-resume/src/record.rs::Record as the consumption contract. The Rust fleet CLI on main runs Claude. Use the approved Codex/OpenCode lifecycle event source to publish the per-session timestamps, advancing turn-end only on a completed turn and ordering it strictly after that turn’s last activity. Check rust/pg-session-resume/src/system.rs:198.

Use pg-session-resume as a path dev-dependency in rust/pg-spawnd/Cargo.toml and update rust/Cargo.lock. Call its public rust/pg-session-resume/src/engine.rs::reap_idle through the production System with fixture roots. A stale PID already records the old launch stopped without signaling the unrelated process at rust/pg-session-resume/src/engine.rs:121. Preserve rust/pg-session-resume/tests/lifecycle.rs::pid_start_mismatch_never_signalled.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target fleet_launch_parity::records::codex_and_opencode_launch_records_feed_idle_reap. Asserts B1's observable. New test in rust/pg-spawnd/tests/fleet_launch/records.rs. Launch Codex and OpenCode fixtures through the typed destination path. Pass the emitted records to reap_idle through the scoped dev-dependency. A complete idle record stops with the original handle. A stale start records the old launch stopped with no signal to the reused PID. Missing turn-end evidence keeps the valid corresponding runtime alive.

## Non-goals

Keep marker publication out of the stop reader. Keep the shared OpenCode database out of the lifecycle path. The data-repository component has its own routing approval and tests.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Both launch fixtures feed the real reaper through the dev-dependency, preserve PID-reuse safety and keep incomplete records ineligible. Obtain the external launcher test path and routing decision before activation. | X1 |

Run the card’s check command: `cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-spawnd -E 'binary(=fleet_launch_parity) & test(=records::codex_and_opencode_launch_records_feed_idle_reap)'`.

## Prerequisites for dispatch

The docs-map owner must land a separate policy change mapping rust/pg-spawnd/src/session/runtime_record.rs to docs/spawner-sessions.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.

## Open questions

- Q1. Which approved Codex/OpenCode event integration supplies marker updates? A (default) Use the data launcher’s existing runtime adapters if both expose reliable turn-completion events. B Add the Rust event adapters under separately approved file scopes. Resolve the data test path and runtime paths with the launcher owner before dispatch.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
