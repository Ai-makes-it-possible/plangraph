# SESSION-STATE-AUTOMATION

- plan_source. Supplied keeper item plangraph:SESSION-STATE-AUTOMATION, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 3b98638820c1ec465ecdf7ad62cf5b224d59b319128b174c59cd94169cd7f488
- tree SHA-256. 414c5dadd5ce1220207ef68c4e6935765978ed964d26164f52f83ae9f6efef3a
- evidence_after_deploy. Required. Retain per-role transcript windows, event completeness comparisons, role-specific GO and rollback evidence and the timed plan-order handoff.

## Objective

Close the staged state-service cutover after both roles meet the digest, event and handoff evidence requirements.

## Decision sources

D-6022, D-6023, D-6025, D-6556, D-6559, D-6560, D-6566, D-6575 and D-6764 define the staged program. docs/state-shadow.md:58 identifies the shadow roles. docs/session-cutover-model.md describes the cutover model. The related SSA-CUT-TIME-BUDGET spec owns class calibration and keeps production activation behind GO. Main’s rust/plangraph-cli/src/state_shadow/mod.rs::run is the shadow CLI and supports a wake check. Shadow output alone cannot prove production adoption.

## State and ownership

State owns observations and durable receipts. Preserve source cursors, deduplication keys, active generation and outstanding obligations over restarts. Keeper remains authoritative for claims and lease grants. The shared journal slice owns persistence on the message store, PG-INBOX consumes it, and the renewal slice owns renewer-token scope under EXEC-OWNER-HEARTBEAT. Adopt one role generation at a time and keep the previous wait configuration available for authorized rollback.

The evidence card runs after both live roles supply receipts. The delivery worker formats and validates those collected facts. A model simulation cannot populate the live evidence rows.

## Call paths

- E1. Verify A prerequisites, then cut over plan-order and then routing on separate GO decisions. Keep a 10-minute digest window and verify urgent events against the ruled class bounds. Preserve the router heartbeat and build-L1 beat.

- E2. Verify B journal and inbox consumption, C generation/adoption under SPAWN-LAUNCH-RECOVERY-DESIGN and SPAWN-SESSION-ADMISSION-DESIGN, D effect receipts under EXT-ACTION-RECEIPTS-DESIGN, E token renewal, F failure-ledger lesson obligations under RT-OVERSIGHT-IMPROVE-LOOP and G direct recipient-state delivery last.

- E3. Generate a role card/handoff from current state and measure time from its publication to the successor’s first action.

## Reuse

Use rust/plangraph-cli/src/state_shadow/journal.rs::commit for existing shadow checkpoint behavior, rust/plangraph-cli/src/state_shadow/wake.rs::check for its role-local wake check, and rust/pg-spawnd/src/session/restart/successor.rs::run for the confirmed successor path. The parent gates acceptance and publication. Each implementation slice owns its production files and tests.

## Tests

The card checks the versioned result available to the worker. Closing the item also requires the operational evidence below.

## Non-goals

Keep the parent clear of service implementation and deployment. B, E, F and G need child plans once A runs. Treat model simulation as pre-cutover evidence.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The rollout custodian supplies a redacted docs/session-state-cutover-evidence.tsv with one row per role. Header fields are role, before_s, after_s, before_calls, after_calls, missing_events, extra_polls, go_ref, rollback_ref, first_action_s and evidence_ref, in that order separated by tabs. Both windows span 7200 seconds. Counts are nonnegative transcript deltas. Journal comparison leaves zero missing events and extra_polls is zero after excluding router heartbeat and build-L1 beat. Record role-specific GO, rollback rehearsal and event/receipt proof references. For plan-order record elapsed seconds from generated handoff publication to first action, strictly below 120. For routing use a dash in first_action_s. | judged: live inputs are collected before the evidence worker runs / the table contains two complete and valid role records / card check exit and committed redacted table |
| B2 | E3 | The plan-order handoff receipt binds generated card publication to the successor’s first action. The reviewer verifies the source timestamps and the under-two-minute result. | judged: both real handoff timestamps are needed / plan-order first action is strictly under 120 seconds / generated handoff and successor action receipts |
| B3 | E1 E2 | The reviewer opens both role-specific GO and rollback receipts and verifies transcript counts, journal completeness, per-class urgent bounds and the allowed polling exceptions. Missing, unresolved or unverified evidence blocks closure. | judged: source attribution requires the cutover custodian / both roles have GO, rollback and verified timing and event thresholds / GO, rollback and transcript receipts |

Run the card’s check command: `awk -F '\t' 'NR==1 {if ($0!="role\tbefore_s\tafter_s\tbefore_calls\tafter_calls\tmissing_events\textra_polls\tgo_ref\trollback_ref\tfirst_action_s\tevidence_ref") exit 1; next} NF!=11 || ($1!="plan-order" && $1!="routing") || seen[$1]++ || $2!="7200" || $3!="7200" || $4!~/^[0-9]+$/ || $5!~/^[0-9]+$/ || $6!="0" || $7!="0" || $8!~/[^[:space:]-]/ || $9!~/[^[:space:]-]/ || $11!~/[^[:space:]-]/ || ($1=="plan-order" && ($10!~/^[0-9]+$/ || $10>=120)) || ($1=="routing" && $10!="-") {exit 1} END {if (NR!=3 || !seen["plan-order"] || !seen["routing"]) exit 1}' docs/session-state-cutover-evidence.tsv`.

## Open questions

- Q1. Which reviewed cutover packet names the role-specific urgent bounds and rollback trigger? A (default) Use SESSION-STATE-CUTOVER-DESIGN plus reviewed SSA-CUT-TIME-BUDGET evidence and separate GO per role. B Keep the role shadow-only until routing approves a revised packet.
- Q2. Who authors B, E, F and G child cards after A? A (default) Route them to the owners of the keeper journal, executor heartbeat, failure ledger and inbox respectively. B Name one integration owner with explicit ordered handoffs.
