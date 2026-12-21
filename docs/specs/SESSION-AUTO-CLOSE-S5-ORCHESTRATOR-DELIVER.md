# SESSION-AUTO-CLOSE-S5-ORCHESTRATOR-DELIVER

- plan_source. Supplied keeper item plangraph:SESSION-AUTO-CLOSE-S5-ORCHESTRATOR-DELIVER, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. aad9055c86ca068bc63b14bd2271feaad19d77bc69c5fee9d12ab722d5dea6cd
- tree SHA-256. 3522b08ee6023c602f2b3e6f166be5735a8f5f57a89bc01488268658900d73b3
- evidence_after_deploy. Publish the skill text after the deliver CLI exists. S2 collects a live delivery witness.

## Objective

Make the fleet fix-round handoff use one exact-head deliver call.

## Decision sources

D-6826 assigns delivery to orchestrators and resumption to code. The same-session clauses in skills/unattended-orchestration/cards/batch.md:4 and skills/batch-writer/SKILL.md:15 cover ownership but leave transport open. This slice makes pg-session-resume deliver the fleet transport. docs/specs/FIX-ROUND-RESUME-THROUGH-SPAWNER.md describes the native Codex path with its own binding and resume entry.

## State and ownership

The orchestrator owns the written findings and reviewed head. Deliver locks and allocates the round. The lifecycle tool owns launch, acknowledgement, retry and refusal. A delivery failure stays with the same lane until reconciled. Recheck the receipt after an uncertain result before retrying.

## Call paths

- E1. Update the batch card, phase skill, batch-writer skill and fix-round procedures with the literal command pg-session-resume deliver --lane LANE --head REVIEWED_HEAD --findings FILE. Apply only to managed fleet lanes covered by the lifecycle record. Bind CI or routing findings to their reviewed head before publication. A refusal instructs the actor to inspect the owned numbered pair and leaves the same lane pending. The native writer transport and reviewer resumption keep their current scope.

## Reuse

Use the deliver contract and the established fix-round head fence in skills/batch-writer/references/procedures.md:63. Native writer transport retains its separately specified ownership until routing explicitly changes it.

Extend the existing repository configuration Rust test target to check the actual fix-round sections. Keep the existing rule-disposition check as an additional smoke check.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target repository_configuration::fleet_fix_round_skills_name_head_bound_deliver. Asserts B1's observable. New test in rust/pg-policy/tests/repository_configuration.rs. Require the literal head-bound command in the actual fleet fix-round sections and a refusal path that preserves the same lane. Remove or alter the command in fixture text and assert the same checker fails.

## Non-goals

Keep review launches, reviewer resumption, thresholds and native Codex continuation on their existing contracts.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | All applicable fix-round sections contain the actual head-bound deliver instruction and preserve the same fleet lane on refusal. Repository rule-disposition checks also pass. | X1 |

Run the card’s check command: `cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-policy -E 'binary(=repository_configuration) & test(=fleet_fix_round_skills_name_head_bound_deliver)'`.

## Open questions

- Q1. Which scope does the routing owner want for this skill edit? A (default) Managed fleet lanes only, preserving the native spawner contract. B Add native routes only after their current exact-host resumption contract is explicitly superseded.
