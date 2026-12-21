# SESSION-STATE-AUTOMATION

- plan_source. Supplied keeper item plangraph:SESSION-STATE-AUTOMATION, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 24dea03f7a2a070f2b1a1bb4b841d8082a581366a183ff22e042ce8ebf84a5d4
- tree SHA-256. 8881c1ee31b851bd9c826806d8ac7e971ac7f10d4cbd38aaa1e7ef68a78781df
- evidence_after_deploy. Required. Retain per-role transcript windows, event completeness comparisons, role-specific GO and rollback evidence and the timed plan-order handoff.

## Objective

Close the staged state-service cutover after both roles meet the digest, event and handoff evidence requirements.

## Decision sources

D-6022, D-6023, D-6025, D-6556, D-6559, D-6560, D-6566, D-6575 and D-6764 define the staged program. docs/state-shadow.md:58 identifies the shadow roles. docs/session-cutover-model.md describes the cutover model. The related SSA-CUT-TIME-BUDGET spec owns class calibration and keeps production activation behind GO. Main’s rust/plangraph-cli/src/state_shadow/mod.rs::run is the shadow CLI and supports a wake check. Shadow output alone cannot prove production adoption.

## State and ownership

State owns observations and durable receipts. Preserve source cursors, deduplication keys, active generation and outstanding obligations over restarts. Keeper remains authoritative for claims and lease grants. The shared journal slice owns persistence on the message store, PG-INBOX consumes it, and the renewal slice owns renewer-token scope under EXEC-OWNER-HEARTBEAT. Adopt one role generation at a time and keep the previous wait configuration available for authorized rollback.

The attended plan-order cutover owner collects the plan-order receipts. The attended routing cutover owner supplies the routing receipts. The plan-order owner assembles both source exports and commits the two redacted, reviewed handoff files under the evidence-input prerequisite. The delivery worker reads them from its immutable dispatch base and publishes the checked report. It stops if either handoff file is missing or unapproved. Synthetic replay and worker-supplied tables cannot replace the role receipts.

## Input handoff

The attended plan-order cutover owner registers the proposed keeper prerequisite plangraph:SESSION-STATE-CUTOVER-EVIDENCE-INPUT and links its reviewed commit before this card is dispatched. The routing cutover owner signs off on the rows for routing. The protected docs/session-state-cutover-input.tsv has exactly the same header and two rows as the report. Its tab-separated columns are role, before_s, after_s, before_calls, after_calls, missing_events, extra_polls, go_ref, rollback_ref, first_action_s and evidence_ref. First-action time for routing is a dash.

The protected docs/session-state-cutover-receipts.tsv is an index of reviewed source receipts with header role, kind, ref, receipt, separated by tabs. It contains one row for each role and kind among go, rollback and evidence. Each ref must match the corresponding rollup field for that exact role and kind. The receipt column is a real locator in the authorized evidence archive. The evidence entry locates a bundle containing both timed transcript windows, journal completeness and urgent timing proof and, for plan-order, the generated-card and first-action receipts. The GO and rollback entries locate the actual authorized decision and verified rehearsal. The cutover reviewer opens all six locators, confirms each binding to the same observed rollout, then approves the handoff commit. Publish only redacted locators or receipt labels that resolve in the authorized archive. The delivery worker cannot manufacture or revise that attestation.

## Call paths

- E1. Verify A prerequisites, then cut over plan-order and then routing on separate GO decisions. Keep a 10-minute digest window and verify urgent events against the ruled class bounds. Preserve the router heartbeat and build-L1 beat.

- E2. Verify B journal and inbox consumption, C generation/adoption under SPAWN-LAUNCH-RECOVERY-DESIGN and SPAWN-SESSION-ADMISSION-DESIGN, D effect receipts under EXT-ACTION-RECEIPTS-DESIGN, E token renewal, F failure-ledger lesson obligations under RT-OVERSIGHT-IMPROVE-LOOP and G direct recipient-state delivery last.

- E3. Generate a role card/handoff from current state and measure time from its publication to the successor’s first action.

## Reuse

Use rust/plangraph-cli/src/state_shadow/journal.rs::commit for the shadow checkpoint, rust/plangraph-cli/src/state_shadow/wake.rs::check for the local wake observation, and rust/pg-spawnd/src/session/restart/successor.rs::run for the confirmed successor path. Implementation slices own their production files. The evidence owner derives the counts from the original role transcripts and verifies their source records before the worker receives either input.

## Tests

The card compares the report byte-for-byte against the approved rollup and verifies its numerical gates and role-bound receipt references against the committed receipt index. The card declares both handoff files as protected check inputs, outside its write set. Reviewers verify the origin and substance of the linked source receipts.

## Non-goals

Keep the parent clear of service implementation and deployment. B, E, F and G need child plans once A runs. Treat model simulation as pre-cutover evidence.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Both roles have approved transcript windows of exactly 7200 seconds. Calls per hour decrease in each role. The journal comparison has zero missing events and the only permitted polling exceptions are the router heartbeat and build-L1 beat. The published report exactly matches the pinned input and all three role-scoped receipt references resolve. | judged: live inputs are collected before the delivery worker runs / the exact comparison and count checks pass / checked report and protected rollup and receipt index |
| B2 | E3 | The plan-order handoff receipt binds generated card publication to the successor’s first action. Elapsed time is strictly below 120 seconds. | judged: both real handoff timestamps are needed / the checked value and original timestamps satisfy the bound / generated handoff and successor action receipts |
| B3 | E1 E2 | The reviewer verifies each role’s GO, rollback, transcript windows, journal comparison and per-class urgent bounds. An unresolved or unverified source blocks closure. | judged: the receipt index is a reviewed export of cutover evidence / each source supports the role and the recorded bounds / actual GO, rollback, transcript and timing proof |

Run the card’s check command: `cmp -s docs/session-state-cutover-input.tsv docs/session-state-cutover-evidence.tsv && awk 'BEGIN{FS="\t"} FILENAME==ARGV[1]{if(FNR==1){if($0!="role\tkind\tref\treceipt")exit 1;next} if(NF!=4||$1!~/^(plan-order|routing)$/||$2!~/^(go|rollback|evidence)$/||$3!~/[^[:space:]-]/||$4!~/[^[:space:]-]/||++n[$1,$2]!=1)exit 1; ref[$1,$2]=$3; total++; next} FNR==1{if($0!="role\tbefore_s\tafter_s\tbefore_calls\tafter_calls\tmissing_events\textra_polls\tgo_ref\trollback_ref\tfirst_action_s\tevidence_ref")exit 1;next} {if(NF!=11||$1!~/^(plan-order|routing)$/||seen[$1]++||$2!=7200||$3!=7200||$4!~/^[0-9]+$/||$5!~/^[0-9]+$/||$5+0 >= $4+0||$6!="0"||$7!="0"||$8!=ref[$1,"go"]||$9!=ref[$1,"rollback"]||$11!=ref[$1,"evidence"]||($1=="plan-order"&&($10!~/^[0-9]+$/||$10>=120))||($1=="routing"&&$10!="-"))exit 1} END{if(total!=6||!seen["plan-order"]||!seen["routing"])exit 1}' docs/session-state-cutover-receipts.tsv docs/session-state-cutover-evidence.tsv`.

## Open questions

- Q1. Which reviewed cutover packet names the role-specific urgent bounds and rollback trigger? A (default) Use SESSION-STATE-CUTOVER-DESIGN plus reviewed SSA-CUT-TIME-BUDGET evidence and separate GO per role. B Keep the role shadow-only until routing approves a revised packet.
- Q2. Who authors B, E, F and G child cards after A? A (default) Route them to the owners of the keeper journal, executor heartbeat, failure ledger and inbox respectively. B Name one integration owner with explicit ordered handoffs.
