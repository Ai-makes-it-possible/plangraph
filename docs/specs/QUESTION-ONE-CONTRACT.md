# QUESTION-ONE-CONTRACT

- plan_source. keeper item plangraph:QUESTION-ONE-CONTRACT. Source digest SHA-256 75f1a81d1196ceed53c4689b1bcca55f24e9f5cc805a22f2c0ae9056e5089611 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 9ea94a58fb6ed1a11fa5d6bf4d7beb005076e397b0024dbfd3710d3c6837ff07
- tree SHA-256. b9ef9425d21bd39f5885287f086bbb546f3f662c60720259d448585f2353863f
- evidence_after_deploy. A card question asked twice has one row; with its signal made to fail, the card still takes the answer within one poll period and `question_outcome` shows it acknowledged once.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A question has one stable id, an answer and the duty to deliver it are one commit, and the Keeper alone decides between answer, default and parking.

## Decision sources

Confirmed at the base, so the premise of the item still holds: `store_card_questions.py::_ask_question` allocates a new row on every call; `_answer_question` commits and the signal to the workflow is best effort (`docs/contract/keeper-contract-v1-inbox.md`); neither looks at the item epoch; the default deadline is timed only in the workflow (`rust/worker/src/workflow.rs::question_step`), which takes the default even when the Keeper refused to record it. The Python Keeper is frozen; Rust adds verbs and hooks as `python/review_return.rs` does, and its own tables as `keeper_commit_map/storage.rs` does.

Decided:

1. **Scope.** The contract is for card questions (table `questions`). Questions to the owner on plan items are the question contract of OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF (identity: item key). `QUESTIONS.md` rows are items in the Keeper and browser-local answers are replaced by the owner service; neither gets a second id.
2. **Table** `question_contract` (created by Rust if absent): `question_id` (primary key, references `questions.id`), `key`, `source_id`, `epoch`, `outcome` (`open`, `answered`, `defaulted`, `parked`, `superseded`), `revision`, `acked_revision`, `consumer`, `resumed_at`, `resume`; unique (`key`, `source_id`). `questions.state` keeps its three values; a parked question stays `open` there.
3. **`question_ask`** `{key, source_id, epoch, replaces?, ...ask_question fields}`: the same `key` and `source_id` returns the existing id when text, default and risk tags match, else `question_changed`. The deadline is not compared, because a retry rebuilds it: the first stands. Row and contract commit together. `replaces` marks the older question `superseded`. The workflow's `source_id` is workflow id, attempt and round. All four verbs pass the project scope and run fence of `ask_question`.
4. **The answer** (hook on `Store._answer_question`): in the same commit the outcome becomes `answered` and `revision` rises. Refused `stale` when the item's epoch differs or the question is superseded.
5. **`question_outcome`** `{question_id, park?}` decides in one transaction with the row locked and returns `{outcome, revision, text}`: answered; else past the deadline with a default and no sensitive tag, `defaulted`; else past the deadline or `park`, `parked`; else `open`. `defaulted` is provisional and kept only here: `questions.state` stays `open`, so the inbox shows it and a human answer takes the normal path and wins. `parked` marks the row `resume` and moves the card to `parked` in this same transaction, and the workflow that receives it calls no `park` of its own.
6. **A late answer to a parked question** puts the card back to open, with the transition of `requeue`, in the answer's commit, once (`resumed_at`).
7. **`question_ack`** `{question_id, revision, consumer}` consumes exactly the outcome that was read. An older revision is refused `outcome_changed` and the caller reads again. For the current one, `first` is true for the first consumer and again for the same `consumer` (workflow id, attempt, round), so a lost reply is simply retried; another consumer gets false. Acknowledging a default records it in the same commit through the existing `question_timeout` path; from then an answer is refused `default_taken`. `question_pending {key}` lists final, unacknowledged outcomes of a card. `question_outcome`, `question_ack` and `question_pending` see only rows of the item's current epoch (another is refused `stale` or not listed), so an answer from before a reopen or a redefinition reaches no prompt. A claim carries only rows marked `resume`: a hook on `Store._commit_claim` moves those of the epoch it ends to the new one and clears the mark, which is how a parked card's late answer reaches its next attempt. An ordinary release and reclaim carries nothing.
8. **Redelivery** is by reading: the workflow signal stays, and the waiting workflow also calls `question_outcome` every 5 minutes. A new attempt of a card reads `question_pending` at its start, puts the answers into its prompt and acknowledges them.
9. **One deadline owner**: the Keeper. The workflow timer only wakes. New workflow calls stand behind `ctx.patched("question-contract-v1")`, so histories replay.
10. `ask_question` without a contract row behaves as today. Risk tags and the linked operator item are unchanged.

## State and ownership

The Keeper owns the outcome and the delivery state. The workflow owns only its wait. No Keeper timer or thread is added.

## Call paths

- E1. The verbs `question_ask`, `question_outcome`, `question_ack`, `question_pending`.
- E2. `answer_question` with the hook, and the claim hook.
- E3. The card workflow's question step and the start of an attempt.

## Reuse

The verb registration and Store transaction of `review_return.rs`, the Store's `_apply_state`, the test Keeper of `test_support/keeper_postgres.rs`, the mock Keeper in `rust/worker/src/keeper.rs`.

## Tests

The Keeper tests start a test Keeper with the hooks. They skip without PostgreSQL (`rust/test_support/keeper_postgres.rs::runtime`), so the card's `check_cmd` fails on the skip line: acceptance needs a database.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::a_repeated_ask_creates_one_question. Asserts B1's one row for a retry made later with a rebuilt deadline, and the refusal of other text.
- X2. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::an_answer_racing_the_timeout_wins. Asserts B3's two concurrent transactions and an answer between `defaulted` and its acknowledgement, which wins while the old revision is refused.
- X3. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::an_answer_racing_or_after_parking_resumes_the_card_once. Asserts B4's both orders and a repeat, with the card parked by the decision itself.
- X4. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::a_stale_epoch_or_superseded_answer_is_refused. Asserts B5's codes, and that an answer committed before a reopen is neither listed, read nor acknowledged while one of a parked card stays listed after the next claim, and that an ordinary release and reclaim lists no old answer, also not one that a claim had carried before.
- X5. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::an_ack_repeats_for_its_consumer_only. Asserts B6's `first` for a retry after a lost reply, not for another consumer.
- X6. E3, changed. cargo target pg-worker::workflow::tests::a_lost_answer_signal_is_redelivered_by_the_poll. Asserts B2's answer without a signal.
- X7. E3, changed. cargo target pg-worker::workflow::tests::a_repeated_answer_signal_repeats_no_action. Asserts B6's single further attempt, also when the first `question_ack` reply is lost.
- X8. E3, changed. cargo target pg-worker::workflow::tests::a_new_attempt_takes_the_pending_answer_once. Asserts B4's prompt and acknowledgement.

## Non-goals

No Temporal Update (waits for the G2 verdict), no inbox page change, no change of the `ask_question` route, no migration of old questions.

## Open for the implementer

Which existing park transition `question_outcome` calls inside its transaction. Default: `Store._apply_state` with the asking run, as the worker park does.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Asking again creates nothing new. | X1 |
| B2 | E3 | A lost dispatch still reaches the card. | X6 |
| B3 | E2 | A human answer beats the default. | X2 |
| B4 | E2 E3 | An answer at or after parking resumes the card once. | X3 X8 |
| B5 | E2 | A stale answer is refused. | X4 |
| B6 | E1 E3 | A repeated reply does nothing twice. | X5 X7 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
