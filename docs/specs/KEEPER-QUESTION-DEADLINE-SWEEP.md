# KEEPER-QUESTION-DEADLINE-SWEEP

- plan_source. Supplied item `plangraph:KEEPER-QUESTION-DEADLINE-SWEEP`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `30ff4f04b48867da01dc38f4598df870336506139bcded7e426657fd5d4abcf2`.
- tree SHA-256. `43f445fef48fb9628d3d0ded0b996550a9f2e92b317720d35d7142bc43ef8e8d`.
- evidence_after_deploy. Report one deadline transition and one owner-required overdue case with anonymized identifiers, then show repeat sweep and restart produce no duplicate answer.

## Objective

Resolve due eligible keeper owner questions from their authorized stored defaults and expose outcomes in the same keeper queue.

## Decision sources

- D-7358 and D-7360 require one keeper owner-question queue carrying options, default and deadline. This item drives its deadline sweep. DATA-REPO-INTO-KEEPER supplies owner item identity and view. Keeper already stores open question rows and answers, guards trusted timeouts and issues an overdue advisory. Temporal has a separate workflow-owned timer path (`src/plangraph/keeper/store_card_questions.py:77`, `src/plangraph/keeper/store_card_questions.py:105`, `src/plangraph/keeper/oversight.py::r5_windows`, `rust/worker/src/workflow_question.rs:193`).
- A due check uses keeper time against the persisted deadline, inclusive at equality. Use the stored option identity as the default, verify eligibility, and retain the risk prohibition in NO_DEFAULT_TAGS. An absent, invalid or prohibited default yields an owner-required overdue finding, never a manufactured answer (`src/plangraph/keeper/store_card_questions.py:112`, `src/plangraph/keeper/store_card_values.py:87`, `src/plangraph/keeper/oversight.py::r5_windows`).
- **Q1. What should the automated outcome authorize?** Options are answering the owner item only or also applying downstream actions explicitly covered by a separately approved policy. Default to recording the answer and auditable resolution only. Route downstream actions through their existing approval path.
- **Q2. What sweep cadence and manual-answer precedence apply?** Options are bounded recurring keeper scans with an immediate catch-up on restart, or waking at the next deadline plus periodic reconciliation. Default to recurring scans and catch-up, with a configured interval approved before rollout. Owner answers already committed before the timeout transaction win. At a race, the first valid committed transition wins and the other caller sees the stored outcome.
- **Q3. How are workflow-linked questions handled?** Options are leaving Temporal in charge of its linked questions or migrating each workflow cohort with an exclusive handoff. Default to leave the existing workflow timer in charge. Keeper sweeps the owner queue class only.

## State and ownership

Keeper owns question/item identity, options, default selection, deadline, answer, role and source. An authorized system action atomically changes an eligible open question and its linked owner item, records one answer and emits one event using their existing state mapping. Re-read current state and the default under the write transaction. A competing answer, changed deadline, cancelled item or changed ownership produces a stale/no-op result. Use bounded ordered scans, with independent items continuing after an individual failure. On missed passes or restart, scan remaining due questions by deadline and stable key. Retain an overdue finding until the owner resolves it and clear it via the existing policy/readback. Preview supplies no writer side effects (`src/plangraph/keeper/store_card_questions.py:105`, `src/plangraph/keeper/store_card_questions.py:123`, `src/plangraph/inbox/routes.py::_list`).

## Call paths

Invoke the Rust sweep from the keeper service's scheduled work and support a single preview/apply pass through the same authority. Use structured keeper owner items to select due candidates. Manual owner answers use the existing answer door and the same state guards. Surface the outcome, chosen option, source and deadline in the keeper question view supplied by DATA-REPO-INTO-KEEPER. Preserve Temporal's timer and answer signaling for workflow-owned questions (`rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve`, `src/plangraph/inbox/routes.py::_answer`, `src/plangraph/keeper/store_card_questions.py::_answer_question`, `rust/worker/src/workflow_question.rs:193`).

## Reuse

Share the existing question_timeout guard, terminal answer/event schema and overdue finding classification. Keep owner-queue projection in the DATA-REPO-INTO-KEEPER item. Wire the rollout before RIN-LEDGER-ARCHIVE-FLIP completes.

## Tests

- `scheduled_sweep_answers_due_owner_question_once` drives the real sweep with a fixed clock before and at the boundary, a missed tick and a restart. Assert one event, one answer and the keeper page state. Base keeper only reports an overdue finding for this owner path.
- `owner_only_and_temporal_questions_are_not_defaulted_by_sweep` drives the same schedule with a risk-tagged, missing-default, invalid-default and a workflow-linked question. Verify only the appropriate owner finding and no new answer.
- `owner_answer_and_timeout_race_commit_one_resolution` drives the normal answer API and sweep with candidate state change, competing scheduler and write failure. Verify the committed winner and subsequent projection.

## Non-goals

A second owner inbox, a timeout for risk-tagged questions, a duplicate Temporal timer, and downstream approvals inferred from timeout.

## Acceptance

Run the card check. A timed synthetic owner question resolves once via the supported keeper path, an owner-required overdue question remains open, and the authenticated page reflects both outcomes across a restart.
