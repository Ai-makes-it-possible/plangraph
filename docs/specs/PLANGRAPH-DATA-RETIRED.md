# PLANGRAPH-DATA-RETIRED

- plan_source. Supplied keeper contract for `plangraph:PLANGRAPH-DATA-RETIRED`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `cfc1cb49d3877316f86e5738f1f5bee0491226d140d69768bd0f776f29dfb633`.
- tree SHA-256. `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy. Attach the closed-dependency snapshot, sanitized host inventory and forge archive readback to the keeper gate.

## Objective

Close the retirement gate after every dependent lane is done and every active data-repository dependency is removed.

## Decision sources

The supplied gate contract requires DATA-NO-CODE-S4-OPS-INSTALLERS, DATA-RULES-DECISIONS-LESSONS-IN-OMNIGRAPH, HANDOFF-CHECK-INTO-PLANGRAPH, OG-MEM-SYNC, OG-WRITER-GRAPH-PUBLIC-FACTS-ONLY and RIN-LEDGER-ARCHIVE-FLIP. The code and rule-migration specs retain their ownership. `docs/specs/DATA-RULES-DECISIONS-LESSONS-IN-OMNIGRAPH.md:15` also places authoritative decisions in the keeper. Verify that ownership and the intended Omnigraph projection when confirming records before archive.

## State and ownership

The keeper holds plan records and closure evidence. Confirm Omnigraph reads for the migrated rule, decision, lesson and knowledge records according to their owner lanes. The original forge repository becomes read-only only after the operator authorizes archive and confirms no active reader or writer remains.

## Call paths

Begin with the keeper dependencies and `deploy/manifest.toml`. Inspect installed, enabled and currently active services as well as their scripts, environment files, unit overrides, schedules and adjacent tool configuration on the approved inventory. A repository grep is a lead for the scan. Confirm effective launch paths for matching references. Record the date, installed release and disposition per host.

## Reuse

Use the migration inventories from DATA-NO-CODE-S4-OPS-INSTALLERS, DATA-RULES-DECISIONS-LESSONS-IN-OMNIGRAPH and HANDOFF-CHECK-INTO-PLANGRAPH. Use the current keeper context readback and the authorized forge metadata readback.

## Tests

The acceptance observations below run against the requested evidence source.

- E1. Capture current keeper completion and evidence for all six direct dependencies.
- B1. Reconcile the full approved host inventory with user and system units, timers, effective launch settings, scheduled jobs and invoked tools. A missing or unreachable host leaves proof incomplete.
- X1. Verify archive state from the forge and repeat the live dependency check. Ignore retained historical mentions only after confirming they cannot launch or write.

## Non-goals

The archive gate owns verification and closure. Code, timer and data repairs belong to the dependent lanes. This item has no repository implementation files.

## Acceptance

Require E1 and B1 before archive, then X1. Read back the keeper gate with the card command and attach the archive status and scope-complete inventory. A blocked host or an active dependency keeps the gate open.

Run `pg-ctx context plangraph:PLANGRAPH-DATA-RETIRED`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. If migrated decisions have both keeper and Omnigraph representations, which is authoritative for retirement? Default. Use the keeper authority in the existing migration spec and verify the Omnigraph projection. Option. Obtain a superseding decision making Omnigraph authoritative before archive.

- Q2. Which operator action owns archiving after the scan? Default. Require scoped approval and forge readback on the approved repository. Option. Link an already authorized DATA-REPO-ARCHIVE action and use its readback.
