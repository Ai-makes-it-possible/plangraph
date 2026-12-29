# OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT

- plan_source. Operator-supplied item plangraph:OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT in the spec-af-2 brief (priority 9, high review). SHA-256 34d69a038033b5ce0a7e02f0dd39fbe135a0c68662fcb36a1004a419dd95254f (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. f55b36c5a37efa0d680cec6f676d3a8c5fc2d9d9fdcd7e9d4c30a65ae0d91fd5
- tree SHA-256. 8eb70db0dda0636cbb7596675b4a8756888271d2a1b71ec5f5ff877cf283a3f9
- evidence_after_deploy. Read back the first live submission and replay with the same reference. Confirm one open item, one asking role and the same printed key. Measure the seven-day no-untracked-questions result after the follow-up checks are installed.

## Dispatch prerequisites

- Held at dispatch false

## Objective

File a question or guided task through one owner command that returns its durable Keeper key.

## Decision sources

The operator's order and current brief supply the intake contract. `owner_web/mod.rs::command` dispatches the owner CLI. `keeper_policy/question_rules.rs` owns shape validation. `ci_watch/keeper.rs::Http::create_items` and `create_checked` call the actual creating route `POST /v1/create_items`. `store_create.py::create_items` authorizes the router or the L1 for its own project. `owner_web/deliver.rs::asker` reads item `owner`.

## State and ownership

Implement `plangraph owner ask FILE` using one JSON object with kind, qualified project, short title, description or task guide, choices, default, blockers, ordered references and asking role. The first `choices.refs` entry is the primary reference. Run the existing question validation and resolve the reference in the filing project: use the canonical item key after following aliases, uppercase canonical decision ID, repository plus PR number, or normalized project-relative document path. Store the same canonical reference used for duplicate detection. Use the caller's own authorized profile and set the Keeper item `owner` to the validated asking role. Keep any human-readable Asked by text secondary to that field.

Search the project's open items of the same kind for that canonical primary reference first, to reuse earlier keys. If absent, derive one deterministic Keeper key from kind, canonical project and canonical primary reference as the project plus `OWNER-ASK-` and the uppercase hex of the first 16 SHA-256 bytes of the serialized JSON array [version 1, kind, canonical project, canonical primary reference]. Use the reusable create writer with one item. Concurrent callers compute the same key. Store uniqueness makes the second create conflict. On conflict or an ambiguous network outcome, read that key back and require same kind/project/reference before returning it as an open item. A terminal match returns its key in a typed already-filed refusal. The existing authorized item operation handles reopening. A different identity under the computed key is an error. If a legacy or concurrent duplicate scan finds multiple open candidates, return a typed ambiguity refusal. Print only the accepted key on success. The caller's authority is checked by the normal route, which refuses ordinary workers without create authority.

## Call paths

- E1. `owner_web/mod.rs::command` → owner intake → existing Keeper question validation and the `create_items` writer.

## Reuse

Use existing question rules, the actual create route and notice consumers. Keep the handoff and runtime changes in the later items below.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target owner_web::commands::owner_ask_reuses_the_open_reference_and_persists_the_asking_role. Asserts B1's result. Exercise missing fields, question and guided task success, replay, two concurrent clients with the same canonical reference, a lost success reply, a pre-existing legacy-key match, a terminal match, and a stable printed key. Read back the `owner` field.

## Non-goals

This first slice files questions and guided tasks. It grants no additional Keeper authority.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The normal owner CLI writes a complete routable item or returns the existing open item key. | X1 |

## Proposed follow-up items

Propose OWNER-CHAT-DECISION-INTAKE for `owner decided`, human-turn binding, time and session, and closing the question or recording the decision. Propose OWNER-TURN-AND-HANDOFF-REQUIRE-PLAN-KEY for the Rust turn-end check, one retry and `handoff_check.rs::check_card`. Propose OWNER-PLAN-REFERENCE-HOURLY-AUDIT for the hourly state, handoff and transcript sweep, two-hour escalation, page count, spawner pack rule, and seven-day proof. For detection validate at least 20 redacted real December messages of each requested class per the brief, with ordinary-message controls.

The card's check command passes.
