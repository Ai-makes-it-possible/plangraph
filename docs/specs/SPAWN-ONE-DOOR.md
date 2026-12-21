# SPAWN-ONE-DOOR

- plan_source. sb1 item contract from the attended batch order, D-6524, D-6528, rule 3.65 and one-door plan v9 closure gate. SHA-256 efa2dec4d8e9a566a276e7aeb2d63a4f043209461bd8291e9ebe09b881a96a62
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. ee18d970153bc05445d317cbe90b2fb88993622b8250f3a90c7ee7903e030db9
- tree SHA-256. a7cca82f39743f52d5c7db24437b35775cfa6c1b200353f84ddad962253b0bd4
- evidence_after_deploy. Attach the full fleet's one-day run/session reconciliation and signed-off launcher inventory for both repositories and every registered host.

## Objective

Close the fleet launch gate after every agent start and its telemetry are attributable to pg-spawnd.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWN-ONE-DOOR — Close the fleet launch gate after every agent start and its telemetry are attributable to pg-spawnd. D-6524, D-6528, rule 3.65 and one-door plan v9 closure gate

- D1. Treat the item as an evidence gate. Record merged or accepted closure for SPAWN-PARITY-FIXTURES, SPAWND-HOST-UNIT, SPAWN-READERS-DECOUPLED, SPAWN-LAUNCH-RECOVERY-DESIGN, PLACEMENT-R9-SESSION-LAUNCH, SPAWNER-PS-ALL-HOSTS, WRITER-BATCH-LEDGER-ENFORCED, SPAWNER-ORCHESTRATOR-PARITY, LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION, PLACEMENT-R10-CUTOVER, SPAWN-DOOR-ENFORCED, SPAWN-FLEET-REGISTRY and step 10 PLACEMENT-R11. Include any later dependency recovered from the approved v9 plan before closing.
- D2. Use pinned Git trees and the verified host registry for launcher inventory. `git ls-files src/plangraph/spawner` currently returns tracked files; closure requires an empty path list. The data repository still has its fleet-launch command at base of its inspected tree. Inspect the host fleet and both repositories for active alternate entry points using the Step 8 classifier as an evidence aid.
- D3. Tie the UTC day telemetry to daemon owner records. Every run/session identity in the complete host inventory must join once to the telemetry database with batch, host, harness and token attribution. Include zero-use records as explicit zero and report missing observations or discrepancies as gate failures. `docs/throughput-telemetry.md:44` describes token inputs; `rust/pg-spawnd/src/records_ps.rs::list` describes fleet projection.

## State and ownership

The operator's closure receipt owns the adjudication, with per-item decision or commit, pinned repo trees, host inventory versions and the exact UTC sampling day and query counts. Record open gaps as unclosed. The gate does not launch work or mutate fleet records.

## Call paths

- E1. Check the pinned source tree, role prompts, `AGENTS.md` and `skills/router-launch/SKILL.md` and other skills/rules for a single launcher mechanism and no legacy tracked launcher files.
- E2. Read the registered host inventory and both record projections, then compare the saved telemetry query output to daemon owner records for the same UTC day.

## Reuse

- R1. Use the existing fleet inventory, `rust/pg-spawnd/src/run_owner_client.rs` owner facts, `rust/pg-spawnd/src/records_ps.rs::list`, and source-policy checks from step 8. Store redacted evidence references in the closure receipt.

## Tests

Use the controlled evidence checks in Acceptance.

## Non-goals

- N1. This gate ships only a closure receipt. Dependencies own launcher, policy, service and telemetry changes.

## Open questions

- What full key follows PLACEMENT-R11 in the approved plan, and are there further closure edges? Options are recover the complete v9 step list or request an explicit closure roster from the driver. Default is leave closure pending until the roster is verified.
- Where should the closure receipt live? Options are a redacted evidence document in the public checkout or an operator-side receipt with a public-safe pointer. Default is the listed redacted document.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | All dependency closures resolve, no alternate launch instructions or legacy source launchers remain, and both trees and all hosts are accounted for. | judged: closure evidence / dependency roster and launch inventory are complete / commit map, repository scan and registry-scoped host inventory |
| I2 | E2 | All run/session identities join exactly once with the required attribution for a full UTC day. | judged: fleet evidence / zero missing, duplicate or unattributed rows / saved counts, query version and daemon record inventory |
