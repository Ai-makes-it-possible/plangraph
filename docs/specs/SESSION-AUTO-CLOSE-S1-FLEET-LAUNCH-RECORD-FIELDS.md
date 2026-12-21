# SESSION-AUTO-CLOSE-S1-FLEET-LAUNCH-RECORD-FIELDS

- plan_source — Supplied keeper item `plangraph:SESSION-AUTO-CLOSE-S1-FLEET-LAUNCH-RECORD-FIELDS`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `63cc7dcbd57f60c98284d7c9f4e5c3dca7e4c8fdab76a98785b2fe5d6236351e`.
- tree SHA-256 — `7bd02a3f0af69ce1fb8f9cfa48e2756448d8ad86ebcd5b40cb206c14efdee603`.
- evidence_after_deploy — Required. Obtain the routing grant and verify destination records and marker cadence before enabling S2.

## Objective

Publish complete launch-owned runtime identity and idle markers for Codex and OpenCode.

## Decision sources

D-6826 assigns launcher production and tool consumption. The data launcher passes metadata and requires a routing D-id. The pinned rust/pg-spawnd/src/session/external_run.rs::register writes a spawner run row before launch and tags it Claude. rust/pg-spawnd/src/session/storage.rs::publish writes the separate fleet launch record after identity resolution. The old brief calls register the launch-record writer. Use the existing publisher as that record’s owner.

## State and ownership

Publish lane, agent, agent-specific handle, pid, pid_start and per-session activity and turn-end paths together after the destination can resolve all required values. The runtime touches only the two marker files. Record marker paths scoped to the current launch. Build identity from the runtime child rather than the short-lived launcher. A failed or partial publication leaves the record ineligible for stop and yields an explicit error. Older records remain readable with existing validation.

## Call paths

E1. Extend typed destination input and the destination fresh/respawn path in rust/pg-spawnd/src/session/mod.rs:384. Pass resolved fields to rust/pg-spawnd/src/session/storage.rs::publish and retain the run association through rust/pg-spawnd/src/session/external_run.rs::register. Forward typed arguments so the destination owns runtime paths and process facts. The external data repository’s router/bin/fleet-launch is the argument-only caller and belongs in its routing-approved change. Its path is relative to that separate repository. Place field validation and marker path binding in a narrow runtime-record module so the existing fleet entry only delegates.

## Reuse

Use rust/pg-spawnd/src/session/storage.rs::atomic_json and rust/pg-session-resume/src/record.rs::Record as the consumption contract. The Rust fleet CLI on main runs Claude. Use the approved Codex/OpenCode lifecycle event source to publish the per-session timestamps, advancing turn-end only on a completed turn and ordering it strictly after that turn’s last activity. Check rust/pg-session-resume/src/system.rs:198.

## Tests

- **X1 · E1 · B1 · changed** — `rust/pg-spawnd/tests/fleet_launch/records.rs` / `codex_and_opencode_launch_records_feed_idle_reap`. Launch both fixtures through the typed entry, assert complete atomic records, then exercise pg-session-resume reap for each on the destination. A stale process start or absent marker keeps it live.

## Non-goals

Keep marker publication out of the stop reader. Keep the shared OpenCode database out of the lifecycle path. The data-repository component has its own routing approval and tests.

## Acceptance

B1. The Rust fixture and the external launcher fixture show both harnesses can publish valid records on the destination and reap safely. Record the external test path after the data owner identifies it.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_launch_parity`.

## Open questions

- Q1. Which approved Codex/OpenCode event integration supplies marker updates? A (default) Use the data launcher’s existing runtime adapters if both expose reliable turn-completion events. B Add the Rust event adapters under separately approved file scopes. Resolve the data test path and runtime paths with the launcher owner before dispatch.

Resolve the docs-map placeholder through the repository fragment naming rule before dispatch. New source and test mappings must point to the documentation in the write set.
