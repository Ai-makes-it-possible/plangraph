# OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT

- plan_source. Operator-supplied item plangraph:OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT in the spec-af-2 brief (priority 9, high review). SHA-256 34d69a038033b5ce0a7e02f0dd39fbe135a0c68662fcb36a1004a419dd95254f (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 044761ecbc8e953a64807ad4987fe9aab2241768ac0fb1a93bb6712e332ec587
- tree SHA-256. 17904a94d53a719ee0281bc56d2178d411395a466aae5b2f6d5223810c28227d
- evidence_after_deploy. Read back the first live submission and replay with the same reference. Confirm one open item, one asking role and the same printed key. Measure the seven-day no-untracked-questions result after the follow-up checks are installed.

## Dispatch prerequisites

- Held at dispatch false

## Objective

File a question or guided task through one owner command that returns its durable Keeper key.

## Decision sources

The operator's order and current brief supply the intake contract. `rust/plangraph-cli/src/owner_web/mod.rs::command` dispatches the existing owner CLI. `keeper_policy/question_rules.rs` owns shape validation and `keeper_define.rs` already defines items. `docs/specs/OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF.md` covers the downstream answer event.

## State and ownership

Implement `plangraph owner ask FILE` with explicit kind, qualified project, short title, description or task guide, choices, default, blockers, references and asking role. Document the form under the keeper-item skill. Validate through the existing rule and write under the caller's own authorized profile. Normalize references using Keeper rules and search for an open item of the same kind and project with the same canonical primary reference. Return its key if found. Use the existing conditional batch writer with a snapshot sequence, re-read after a race, and never create a second open item for the same intake. Save the asking role using the existing Asked by convention and print only the accepted key on success.

## Call paths

- E1. `owner_web/mod.rs::command` → owner intake → existing Keeper question validation and batch writer.

## Reuse

Use existing question rules, batch write, and notice consumers. Keep the handoff and runtime changes in the later items below.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target owner_web::commands::owner_ask_reuses_the_open_reference_and_persists_the_asking_role. Asserts B1's result. Exercise missing fields, question and guided task success, replay, concurrent duplicate prevention and stable printed key.

## Non-goals

This first slice files questions and guided tasks. It grants no additional Keeper authority.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The normal owner CLI writes a complete routable item or returns the existing open item key. | X1 |

## Proposed follow-up items

Propose OWNER-CHAT-DECISION-INTAKE for `owner decided`, human-turn binding, time and session, and closing the question or recording the decision. Propose OWNER-TURN-AND-HANDOFF-REQUIRE-PLAN-KEY for the Rust turn-end check, one retry and `handoff_check.rs::check_card`. Propose OWNER-PLAN-REFERENCE-HOURLY-AUDIT for the hourly state, handoff and transcript sweep, two-hour escalation, page count, spawner pack rule, and seven-day proof. For detection validate at least 20 redacted real December messages of each requested class per the brief, with ordinary-message controls.

The card's check command passes.
