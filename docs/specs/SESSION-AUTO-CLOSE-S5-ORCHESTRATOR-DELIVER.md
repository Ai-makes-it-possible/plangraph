# SESSION-AUTO-CLOSE-S5-ORCHESTRATOR-DELIVER

- plan_source — Supplied keeper item `plangraph:SESSION-AUTO-CLOSE-S5-ORCHESTRATOR-DELIVER`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `d4c57c68c7622767657b02f1ed09e4abd0ad536bf622751f21d952ac1af31e15`.
- tree SHA-256 — `7b9d9f813efe6447a89791c563b8d7204c9c26f8b83f5a1c28532cc89c3d3d9e`.
- evidence_after_deploy — Publish the skill text after the deliver CLI exists. S2 collects a live delivery witness.

## Objective

Make the fleet fix-round handoff use one exact-head deliver call.

## Decision sources

D-6826 assigns delivery to orchestrators and resumption to code. The same-session clauses in skills/unattended-orchestration/cards/batch.md:4 and skills/batch-writer/SKILL.md:15 cover ownership but leave transport open. This slice makes pg-session-resume deliver the fleet transport. docs/specs/FIX-ROUND-RESUME-THROUGH-SPAWNER.md describes the native Codex path with its own binding and resume entry.

## State and ownership

The orchestrator owns the written findings and reviewed head. Deliver locks and allocates the round. The lifecycle tool owns launch, acknowledgement, retry and refusal. A delivery failure stays with the same lane until reconciled. Recheck the receipt after an uncertain result before retrying.

## Call paths

E1. Update the batch card, phase skill, batch-writer skill and fix-round procedures to pass lane, full reviewed head and findings bytes using the CLI contract from SESSION-CLOSE-FINDINGS-CONTRACT. Apply only to lanes covered by the fleet lifecycle record. Include CI red and routing findings only when they have the matching head and can be delivered as the numbered round.

## Reuse

Use the deliver contract and the established fix-round head fence in skills/batch-writer/references/procedures.md:63. Native writer transport retains its separately specified ownership until routing explicitly changes it.

## Tests

Acceptance uses the existing checks and the recorded operational evidence below.

## Non-goals

Keep review launches, reviewer resumption, thresholds and native Codex continuation on their existing contracts.

## Acceptance

B1. Repository skill checks pass and a fleet fix-round instruction walk-through uses the deliver command and its matching head, with no fresh writer action in the refusal path.

Run `python3 -m pytest -q tests/test_skill_rule_disposition.py`.

## Open questions

- Q1. Which scope does the routing owner want for this skill edit? A (default) Managed fleet lanes only, preserving the native spawner contract. B Add native routes only after their current exact-host resumption contract is explicitly superseded.
