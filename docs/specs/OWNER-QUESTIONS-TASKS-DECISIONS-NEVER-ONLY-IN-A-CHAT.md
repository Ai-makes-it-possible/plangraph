# OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT

- plan_source. Operator-supplied item plangraph:OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT in the spec-af-2 brief (priority 9, high review). SHA-256 34d69a038033b5ce0a7e02f0dd39fbe135a0c68662fcb36a1004a419dd95254f (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 48d6c7ffac9b3ac826b92e8e6373e3b2372ca0ab8dfead500bfdb5304a726a1a
- tree SHA-256. 582a3714477b6f39a7554f399f46b7771e8b80c625be11067da677a044342f5f
- evidence_after_deploy. Read back the first authorized submission and replay its reference. Verify one open item, the recorded asking role and the same printed key.

## Dispatch prerequisites

- Held at dispatch false

## Objective

File a question or guided task through owner ask and return its durable Keeper key.

## Decision sources

owner_web/mod.rs::command dispatches the CLI, keeper_policy/question_rules.rs validates the question contract, and ci_watch/keeper.rs::Http::create_checked calls POST /v1/create_items. store_create.py::Store._create invokes _assert_unlocked before returning conflict for a duplicate key. store.py::_assert_unlocked refuses cancelled and answered rows with locked.

## State and ownership

Accept one JSON object with project, kind, title, description, choices and owner. Accept question or operator_task as kind, with the task guide in description for operator_task. Keep options, default, blocks and ordered refs inside choices. Treat owner as the asking role. Validate using the existing question rules. Validate all references against the filing project. Use the first choices.refs entry as primary. Canonicalize it using the existing reference rules: resolved item alias, uppercase decision ID, repository and PR number, or normalized project-relative document. Persist that same identity and put the validated asking role in the item owner field consumed by owner_web/deliver.rs::asker.

Search open items of the same kind and project for the canonical primary reference. Reuse a unique match and refuse multiple matches. Otherwise derive the stable key OWNER-ASK- plus uppercase hex of the first 16 SHA-256 bytes of the compact UTF-8 JSON array [1, kind, canonical project, canonical primary reference string]. Serialize that last string as item:PROJECT:KEY, decision:D-N, pr:REPOSITORY#NUMBER, or doc:REPOSITORY:PATH. Submit one item through the current create route with caller authority. Preserve create_checked's typed refusal code when available. On conflict, locked or a transport failure with unknown outcome, read back the computed key. Return it only for the same identity in open state. A matching non-open item returns an already-filed refusal naming its key and current state. An identity mismatch is an error. If the read is absent or unavailable, surface the original outcome and leave the same key safe to retry. Success prints only the key.

## Call paths

- E1. owner_web/mod.rs::command → owner_web/intake.rs → shared question validation and current Keeper create client.

## Reuse

Extend the existing Keeper client and owner_web/stub.rs; its current route table has no create_items handler. Implement the fixture route in stub/create.rs with the production reply shape and duplicate outcomes. Document the form under the keeper-item skill and map intake.rs and the stub route source to docs/owner-web.md.

## Tests

- X1. E1, changed. cargo target owner_web::commands::owner_ask_reuses_the_open_reference_and_persists_the_asking_role. Asserts B1's result. Use the existing fake Keeper to exercise missing fields, valid question and guided task, saved owner field, canonical replay, older open key, concurrent create conflict and a lost success reply.
- X2. E1, changed. cargo target owner_web::commands::owner_ask_reads_back_a_locked_computed_key. Asserts B1's result. Use separate cancelled and answered fixtures returning locked before conflict. Assert read-back and the matching terminal-key refusal. Include a mismatched identity and a create-authority refusal.

## Non-goals

Human-turn decision capture, end-of-turn and handoff checks and the hourly audit follow separately.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The CLI files a complete routable item once and distinguishes an already-filed terminal item during retry. | X1 X2 |
