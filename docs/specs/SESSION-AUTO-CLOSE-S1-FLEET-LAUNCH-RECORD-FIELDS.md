# SESSION-AUTO-CLOSE-S1-FLEET-LAUNCH-RECORD-FIELDS

- plan_source. Supplied keeper item plangraph:SESSION-AUTO-CLOSE-S1-FLEET-LAUNCH-RECORD-FIELDS, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. fa9f8429d1d37216dfff80fd97ecff0b81b17a91eec7a61005be3705aaef98e0
- tree SHA-256. 5ee11ad4592fbd9cbb4014c785f05697830a20cb3abaf97a7b48bb022594acd5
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

- X1. E1, changed. cargo target fleet_launch_parity::records::codex_and_opencode_launch_records_feed_idle_reap. Asserts B1's observable. New test in rust/pg-spawnd/tests/fleet_launch/records.rs. Launch the two fixtures through the typed destination path and pass the records to reap_idle. Require the complete idle record to stop with its original handle, the stale identity to stop the old record without signaling the reused PID, and a missing marker to leave its matching runtime live. The custom harness in rust/pg-spawnd/tests/fleet_launch_parity.rs:70 lists records::codex_and_opencode_launch_records_feed_idle_reap and dispatches that exact name to the records fixture before the parity-only guard at rust/pg-spawnd/tests/fleet_launch_parity.rs:89. List and dispatch share the same exact name. A direct unfiltered run also executes it. X1 remains Linux-only.

## Non-goals

Keep marker publication out of the stop reader. The custom Linux test harness registers X1 without changing the parity, shadow or unresolved-job selectors. Keep the shared OpenCode database out of the lifecycle path. The data-repository component has its own routing approval and tests.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Both launch fixtures feed the real reaper through the dev-dependency, preserve PID-reuse safety and keep incomplete records ineligible. Obtain the external launcher test path and routing decision before activation. | X1 |

Run the card’s check command: `cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-spawnd -E 'binary(=fleet_launch_parity) & test(=records::codex_and_opencode_launch_records_feed_idle_reap)'`.

## Prerequisites for dispatch

The docs-map owner registers the proposed keeper item plangraph:SESSION-CLOSE-DOCS-MAP and lands its mapping of rust/pg-spawnd/src/session/runtime_record.rs to docs/spawner-sessions.md before this card is admitted. Compute the canonical fragment from that exact source pattern with rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path, and reconcile docs-map.d/unmapped.json if the mapping covers existing inventory paths.

The implementation card uses the already-landed mapping. It carries no unresolved fragment path or policy edit.

## Open questions

- Q1. Which approved Codex/OpenCode event integration supplies marker updates? A (default) Use the data launcher’s existing runtime adapters if both expose reliable turn-completion events. B Add the Rust event adapters under separately approved file scopes. Resolve the data test path and runtime paths with the launcher owner before dispatch.
