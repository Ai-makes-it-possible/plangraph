# PLANGRAPH-DATA-RETIRED

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 8a3bc9883e0530518fdf8fd5c4ee791d73f5af302d7c6a19de1f56da6b255b32
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 2ae61661f31e35ad3bd7961a5704058683a8bb6fd5d7ff05782f2463ed6ae8f3
- tree SHA-256. 7d5265bd835f0013bea24d85fdda0642d3083570c601688ca696c461181d691e
- evidence_after_deploy. Attach the closed-dependency snapshot, sanitized host inventory and forge archive readback to the keeper gate.

## Objective

Close the retirement gate after every dependent lane is done and every active data-repository dependency is removed.

## Decision sources

The supplied gate contract requires DATA-NO-CODE-S4-OPS-INSTALLERS, DATA-RULES-DECISIONS-LESSONS-IN-OMNIGRAPH, HANDOFF-CHECK-INTO-PLANGRAPH, OG-MEM-SYNC, OG-WRITER-GRAPH-PUBLIC-FACTS-ONLY and RIN-LEDGER-ARCHIVE-FLIP. The code and rule-migration specs retain their ownership. `docs/specs/DATA-RULES-DECISIONS-LESSONS-IN-OMNIGRAPH.md:15` also places authoritative decisions in the keeper. Verify that ownership and the intended Omnigraph projection when confirming records before archive.

## State and ownership

The keeper holds plan records and closure evidence. Confirm Omnigraph reads for the migrated rule, decision, lesson and knowledge records according to their owner lanes. The original forge repository becomes read-only only after the operator authorizes archive and confirms no active reader or writer remains.

## Call paths

Begin with the keeper dependencies and `deploy/manifest.toml`. Reconcile installed, enabled and currently active services, jobs, timers, settings and their invoked scripts across the approved host inventory. Attach the sanitized scan with `pg incident` to the retirement gate before closing. Read it back with `pg show --json` through `src/plangraph/keeper/cli_verbs.py::cmd_show` and check live archive metadata using the authorized forge CLI. Use `gh repo view` only with the explicitly approved repository and capture the archive state in the incident before the gate closes.

## Reuse

Use the migration inventories from DATA-NO-CODE-S4-OPS-INSTALLERS, DATA-RULES-DECISIONS-LESSONS-IN-OMNIGRAPH and HANDOFF-CHECK-INTO-PLANGRAPH. Use the current keeper context readback and the authorized forge metadata readback.

## Entry points

- E1. Keeper dependency and host scan readback.
- E2. Authorized forge metadata and Keeper show.

## Tests

The card command asserts the evidence shape. The live observations in Acceptance supply the judged evidence.

## Non-goals

The archive gate owns verification and closure. Code, timer and data repairs belong to the dependent lanes. This item has no repository implementation files.

## Acceptance

Supply PG_DATA_ARCHIVE_REPO for the authorized repository. The card command checks live forge archive state and the six named completed keeper dependencies. The attached incident text carries marker `data-retirement-scan`, repository, archived state, the approved host-role list and one host result per role with scan complete, zero active readers, zero active writers and an evidence locator. An empty roster, missing scan, incomplete host or active dependency keeps the gate open. Compare the incident roster to the independent approved inventory before closing.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | All dependencies are complete and the approved host scan has zero active readers and writers. | judged E1: inventory coverage requires operator review / compare report to approved host inventory / scoped sanitized scan |
| B2 | E2 | Live archive is read-only and the structured archive and scan evidence is attached. | judged E2: forge observation requires authorization / check archived flag and matching incident marker / CLI archive and Keeper output |

Run the card's `check_cmd` from the repository root.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. If migrated decisions have both keeper and Omnigraph representations, which is authoritative for retirement? Default. Use the keeper authority in the existing migration spec and verify the Omnigraph projection. Option. Obtain a superseding decision making Omnigraph authoritative before archive.

- Q2. Which operator action owns archiving after the scan? Default. Require scoped approval and forge readback on the approved repository. Option. Link an already authorized DATA-REPO-ARCHIVE action and use its readback.
