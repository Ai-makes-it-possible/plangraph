# SESSION-STATE-AUTOMATION

- plan_source — Supplied keeper item `plangraph:SESSION-STATE-AUTOMATION`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `e8663ad79d3fca51bf00975ce1cb04b4a935f540a74386ef75316907dcf51c95`.
- tree SHA-256 — `6d48124eef8310543ef7b8269e871751d78470b229053f31155eeba1fd933ef9`.
- evidence_after_deploy — Required. Retain per-role transcript windows, event completeness comparisons, role-specific GO and rollback evidence and the timed plan-order handoff.

## Objective

Close the staged state-service cutover after both roles meet the digest, event and handoff evidence requirements.

## Decision sources

D-6022, D-6023, D-6025, D-6556, D-6559, D-6560, D-6566, D-6575 and D-6764 define the staged program. docs/state-shadow.md:58 identifies the shadow roles. docs/session-cutover-model.md describes the cutover model. The related SSA-CUT-TIME-BUDGET spec owns class calibration and keeps production activation behind GO. Main’s rust/plangraph-cli/src/state_shadow/mod.rs::run is the shadow CLI and supports a wake check. Shadow output alone cannot prove production adoption.

## State and ownership

State owns observations and durable receipts. Preserve source cursors, deduplication keys, active generation and outstanding obligations over restarts. Keeper remains authoritative for claims and lease grants. The shared journal slice owns persistence on the message store, PG-INBOX consumes it, and the renewal slice owns renewer-token scope under EXEC-OWNER-HEARTBEAT. Adopt one role generation at a time and keep the previous wait configuration available for authorized rollback.

## Call paths

E1. Verify A prerequisites, then cut over plan-order and then routing on separate GO decisions. Keep a 10-minute digest window and verify urgent events against the ruled class bounds. Preserve the router heartbeat and build-L1 beat. E2. Verify B journal and inbox consumption, C generation/adoption under SPAWN-LAUNCH-RECOVERY-DESIGN and SPAWN-SESSION-ADMISSION-DESIGN, D effect receipts under EXT-ACTION-RECEIPTS-DESIGN, E token renewal, F failure-ledger lesson obligations under RT-OVERSIGHT-IMPROVE-LOOP and G direct recipient-state delivery last. E3. Generate a role card/handoff from current state and measure time from its publication to the successor’s first action.

## Reuse

Use rust/plangraph-cli/src/state_shadow/journal.rs::commit for existing shadow checkpoint behavior, rust/plangraph-cli/src/state_shadow/wake.rs::check for its role-local wake check, and rust/pg-spawnd/src/session/restart/successor.rs::run for the confirmed successor path. The parent gates acceptance and publication. Each implementation slice owns its production files and tests.

## Tests

Acceptance uses the existing checks and the recorded operational evidence below.

## Non-goals

Keep the parent clear of service implementation and deployment. B, E, F and G need child plans once A runs. Treat model simulation as pre-cutover evidence.

## Acceptance

B1. Compare model calls per hour in two-hour transcript windows before and after, for each role. Verify every observed source event entered the journal and no session cron/poll remains beyond the two exceptions. B2. Witness plan-order first action within two minutes from a generated card. B3. Record GO, rollback rehearsal and slice receipts in the cutover evidence index.

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-session-cutover-model`.

## Open questions

- Q1. Which reviewed cutover packet names the role-specific urgent bounds and rollback trigger? A (default) Use SESSION-STATE-CUTOVER-DESIGN plus reviewed SSA-CUT-TIME-BUDGET evidence and separate GO per role. B Keep the role shadow-only until routing approves a revised packet.
- Q2. Who authors B, E, F and G child cards after A? A (default) Route them to the owners of the keeper journal, executor heartbeat, failure ledger and inbox respectively. B Name one integration owner with explicit ordered handoffs.
