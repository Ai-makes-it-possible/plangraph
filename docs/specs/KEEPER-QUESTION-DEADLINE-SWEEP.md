# KEEPER-QUESTION-DEADLINE-SWEEP

- plan_source. Supplied item `plangraph:KEEPER-QUESTION-DEADLINE-SWEEP`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `3362c8ec87e049106d0124e1329547407b4d52a03cedcc27a473fdfeeeeb17c0`.
- tree SHA-256. `df53168c89a1fce4b4c60fbc976e02ea91452bb802db4407c89bcc7b52b77974`.
- evidence_after_deploy. Report one deadline transition and one owner-required overdue case with anonymized identifiers, then show repeat sweep and restart produce no duplicate answer.

## Objective

Resolve due eligible keeper owner questions from their authorized stored defaults and expose outcomes in the same keeper queue.

## Decision sources

- D-7358 and D-7360 require one keeper owner-question queue with options, default and deadline. DATA-REPO-INTO-KEEPER supplies its storage and presentation. The link already exists as `questions.key REFERENCES items(key)`. For a keeper owner question, use the `question` kind and the operator flag, with structured options and default ID in `items.choices`. The linked row stores the opened question's default ID as `default_answer`, exact deadline and risk tags. The existing API commits the question row, answer and resolution event under one transaction (`src/plangraph/keeper/schema_pg.py:88`, `src/plangraph/keeper/schema_pg_baseline.py:26`, `src/plangraph/keeper/item_fields.py::check_choices`, `src/plangraph/keeper/store_card_questions.py:103`).
- Submit a timeout through the existing keeper door when the linked owner question is due. Use the stored operational deadline, with equality eligible, and require that the stored default matches a valid choice for that owner question. The keeper API remains the definitive guard for deadline, risk, role, stored default and terminal state. Missing, invalid or prohibited defaults leave an owner-required overdue finding (`src/plangraph/keeper/store_card_values.py:87`, `src/plangraph/keeper/store_card_questions.py:112`, `src/plangraph/keeper/oversight.py::r5_windows`).
- **Q1. What should the automated outcome authorize?** Options are recording the answer only or also applying downstream actions under a separately approved policy. Default to answer and auditable resolution. Keep downstream approvals at their existing entry points.
- **Q2. What sweep cadence and manual-answer precedence apply?** Options are bounded recurring scans with catch-up on restart, or waking at the next deadline plus reconciliation. Default to recurring scans and catch-up with an approved interval. When an owner answer races the deadline action, the first valid committed resolution wins.
- **Q3. How are workflow-linked questions handled?** Options are to leave Temporal in charge or explicitly hand a cohort over with one timer owner. Default to Temporal for questions with workflow execution ownership or unclear ownership. Keeper only sweeps proven owner questions.
- **Q4. Should timeout also transition the linked item row?** Options are to project resolution from the linked question row or to add a separately scoped native transaction that also changes item state. Default to projection. The existing API updates the question, answer and event atomically. It does not mutate `items.state` (`src/plangraph/keeper/store_card_questions.py:123`, `src/plangraph/keeper/store_card_questions.py:138`).
- **Q5. May options or defaults be edited while an owner question is open?** Options are an immutable opened option set, with amendments opening a successor question, or versioned edits backed by a new compare-and-set contract. Default to an immutable opened set. Use the stored operational default and deadline. An owner item/row mismatch or unknown history requires manual resolution. Do not enable sweeping on a cohort where live option edits cannot be fenced by the owner writer contract.


## State and ownership

Keeper owns question identity, option choices, default, exact deadline and the answer. The Rust sweep selects due candidates from committed owner-item and question data and never writes answers, changes item state, or implements the transaction guard. Keep the linked row's open choice/default snapshot stable until resolution. The server rechecks each accepted timeout in the existing transaction. Its open-state conditional write makes a resolution single-winner across parallel loops, manual answers and retries. On conflict or a lost reply, read back the recorded answer. A restart picks up unresolved due rows in deadline/key order. One failed candidate does not prevent the rest of a bounded pass. Reflect resolved state through the owner queue's join, and retain an overdue finding for owner cases the sweep cannot resolve (`src/plangraph/keeper/store_card_questions.py::_answer_question`, `src/plangraph/inbox/routes.py::_list`, `src/plangraph/keeper/oversight.py::r5_windows`).


## Call paths

Declare `mod question_deadline;` in `refresh_preview/daemon.rs` and place the module at `refresh_preview/daemon/question_deadline.rs`. Schedule it after keeper readiness and stop it with the daemon. Use the same scan for scheduled work and manual read-only preview. From Rust, invoke the existing `POST /v1/answer_question` with `question_id` and `source: "question_timeout"`, omitting answer text. Use an authenticated system principal scoped to the owner item, mirroring the worker's timeout request shape. A router records the owner's manual answer through the same door with `source: "answer"`. The Rust sweep does not call the store directly or impersonate a Temporal workflow. Answer source, option and deadline appear in the keeper projection from DATA-REPO-INTO-KEEPER (`rust/worker/NEEDS_INPUT.md:35`, `rust/worker/src/keeper.rs::record_question_timeout`, `src/plangraph/inbox/routes.py::_answer`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve`).


## Reuse

Reuse the existing answer route, role and deadline gate, transaction, answer and resolution event, and overdue finding. Keep `store_card_questions.py` read-only. D-7207 and D-7358 supply no Python budget here. Depend on DATA-REPO-INTO-KEEPER for stable owner choice/open-question identity and page projection. Complete the sweep before RIN-LEDGER-ARCHIVE-FLIP archives the old queue.


## Tests

- `scheduled_sweep_answers_due_owner_question_once` drives the real sweep with a fixed clock before and at the boundary, a missed tick and a restart. Assert one answer and one resolution event, the projected owner queue state, and the unchanged linked item state under the default selected in Q4. Base keeper only reports an overdue finding for this owner path.
- `owner_only_and_temporal_questions_are_not_defaulted_by_sweep` drives the same schedule with a risk-tagged, missing-default, invalid-default and a workflow-linked question. Verify only the appropriate owner finding and no new answer.
- `owner_answer_and_timeout_race_commit_one_resolution` drives POST /v1/answer_question for both callers with candidate state change, competing scheduler and write failure. Verify the committed winner and subsequent projection.

## Non-goals

A second owner inbox, a timeout for risk-tagged questions, a duplicate Temporal timer, and downstream approvals inferred from timeout.

## Acceptance

Run the card check. A timed synthetic owner question resolves once via the supported keeper path, an owner-required overdue question remains open, and the authenticated page reflects both outcomes across a restart.
