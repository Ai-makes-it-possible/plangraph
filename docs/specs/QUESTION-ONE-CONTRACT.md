# QUESTION-ONE-CONTRACT

- plan_source. keeper item plangraph:QUESTION-ONE-CONTRACT. Source digest SHA-256 75f1a81d1196ceed53c4689b1bcca55f24e9f5cc805a22f2c0ae9056e5089611 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 306ae1426db2bc88db874d23a5491379945e60fb9519bbc5ea0f80cd66ce893a
- tree SHA-256. 763dbf406f2cac1bfd4c365cf3e928acfbc314c2429daf3419750228771557e3
- evidence_after_deploy. A card question asked twice has one row; with its signal made to fail, the card still takes the answer within one poll period and `question_outcome` shows it acknowledged once.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A question has one stable id, an answer and the duty to deliver it are one commit, and the Keeper alone decides between answer, default and parking.

## Decision sources

Confirmed at the base, so the premise of the item still holds: `store_card_questions.py::_ask_question` allocates a new row on every call; `_answer_question` commits and the signal to the workflow is best effort (`docs/contract/keeper-contract-v1-inbox.md`); neither looks at the item epoch; the default deadline is timed only in the workflow (`rust/worker/src/workflow.rs::question_step`), which takes the default even when the Keeper refused to record it. The Python Keeper is frozen; Rust adds verbs and hooks as `python/review_return.rs` does, and its own tables as `keeper_commit_map/storage.rs` does.

Decided:

1. **Scope.** The contract is for card questions (table `questions`). The owner's answers to plan items already have a stable id (item key and `replaces`) and a delivery acknowledgement (OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF). `QUESTIONS.md` rows are items in the Keeper and browser-local answers are replaced by the owner service; neither gets a second id.
2. **Table** `question_contract` (created by Rust if absent): `question_id`, `source_id`, `epoch`, `outcome` (`open`, `answered`, `defaulted`, `parked`, `superseded`), `delivery` (`none`, `due`, `acked`), `parked_at`, `consumed_at`, `resumed_at`; unique (`key`, `source_id`). `questions.state` keeps its three values; a parked question stays `open` there.
3. **`question_ask`** `{key, source_id, epoch, replaces?, ...ask_question fields}`: the same `key` and `source_id` returns the existing id (other text is refused `question_changed`); row and contract commit together. `replaces` marks the older question `superseded`. The workflow's `source_id` is workflow id, attempt and round.
4. **The answer** (hook on `Store._answer_question`): in the same commit the row becomes `answered`, `delivery: due`. Refused `stale` when the item's epoch differs or the question is superseded. Project scope is checked as today.
5. **`question_outcome`** `{question_id, park?}` decides inside one transaction with the row locked: answered; else past the deadline with a default and no sensitive tag, `defaulted` (recorded as `question_timeout`); else past the deadline or `park`, `parked`; else `open`. So an answer committed before this transaction always wins over the default and over parking. After `defaulted` has been acknowledged, an answer is refused `default_taken`; before that it wins.
6. **A late answer to a parked question** puts the card back to open, with the transition of `requeue`, in the answer's commit, once (`resumed_at`).
7. **`question_ack`** `{question_id}` marks consumption and returns `first: true` only once; the consumer acts only then. `question_pending {key}` lists answered, unacknowledged questions of a card.
8. **Redelivery** is by reading: the workflow signal stays, and the waiting workflow also calls `question_outcome` every 5 minutes. A new attempt of a card reads `question_pending` at its start, puts the answers into its prompt and acknowledges them.
9. **One deadline owner**: the Keeper. The workflow timer only wakes; it takes a default only when `question_outcome` says `defaulted`, and parks when it says `parked`. New workflow calls stand behind `ctx.patched("question-contract-v1")`, so histories replay.
10. `ask_question` without a contract row behaves as today. Risk tags and the linked operator item are unchanged.

## State and ownership

The Keeper owns the outcome and the delivery state. The workflow owns only its wait. No Keeper timer or thread is added.

## Call paths

- E1. The verbs `question_ask`, `question_outcome`, `question_ack`, `question_pending`.
- E2. `answer_question` with the hook.
- E3. The card workflow's question step and the start of an attempt.

## Reuse

The verb registration and Store transaction of `review_return.rs`, the Store's `_apply_state`, the test Keeper of `test_support/keeper_postgres.rs`, the mock Keeper in `rust/worker/src/keeper.rs`.

## Tests

The Keeper tests start a test Keeper with the hooks and follow the skip rule of the other database tests.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::a_repeated_ask_creates_one_question. Asserts B1's one row and the refusal of other text.
- X2. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::an_answer_racing_the_timeout_wins. Asserts B3's two concurrent transactions.
- X3. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::an_answer_racing_or_after_parking_resumes_the_card_once. Asserts B4's both orders and a repeat.
- X4. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::a_stale_epoch_or_superseded_answer_is_refused. Asserts B5's codes.
- X5. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::question_contract::tests::a_second_ack_is_not_first. Asserts B6's flag and one consumption.
- X6. E3, changed. cargo target pg-worker::workflow::tests::a_lost_answer_signal_is_redelivered_by_the_poll. Asserts B2's answer without a signal.
- X7. E3, changed. cargo target pg-worker::workflow::tests::a_repeated_answer_signal_repeats_no_action. Asserts B6's single further attempt.
- X8. E3, changed. cargo target pg-worker::workflow::tests::a_new_attempt_takes_the_pending_answer_once. Asserts B4's prompt and acknowledgement.

## Non-goals

No Temporal Update (waits for the G2 verdict), no inbox page change, no change of the `ask_question` route, no migration of old questions.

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
