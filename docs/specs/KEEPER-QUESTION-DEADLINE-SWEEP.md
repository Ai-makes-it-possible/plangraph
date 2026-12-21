# KEEPER-QUESTION-DEADLINE-SWEEP

- plan_source. Supplied item `plangraph:KEEPER-QUESTION-DEADLINE-SWEEP`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `cc9f56a21098551ba5df04c38d923ba0da00fb5b2b0b21c3fdb16a1545c0e020`.
- tree SHA-256. `4fa11ed091316f005b9f6c4047b0c5625c484f90909d481ff01c9b4b5beb6357`.
- evidence_after_deploy. Report one deadline transition and one owner-required overdue case with anonymized identifiers, then show repeat sweep and restart produce no duplicate answer.

## Objective

Resolve due eligible keeper owner questions from their authorized stored defaults and expose outcomes in the same keeper queue.

## Decision sources

- D-7358 and D-7360 require one keeper owner-question queue with options, default and deadline. DATA-REPO-INTO-KEEPER supplies its storage and presentation. The link already exists as `questions.key REFERENCES items(key)`. For a keeper owner question, use the `question` kind and the operator flag, with structured options and default ID in `items.choices`. The linked row stores the opened question's default ID as `default_answer`, exact deadline and risk tags. The existing API commits the question row, answer and resolution event under one transaction (`src/plangraph/keeper/schema_pg.py:88`, `src/plangraph/keeper/schema_pg_baseline.py:26`, `src/plangraph/keeper/item_fields.py::check_choices`, `src/plangraph/keeper/store_card_questions.py:103`).
- Submit a timeout through the existing keeper door when the linked owner question is due. Use the stored operational deadline, with equality eligible, and require that the stored default matches a valid choice for that owner question. The keeper API remains the definitive guard for deadline, risk, role, stored default and terminal state. Missing, invalid or prohibited defaults leave an owner-required overdue finding (`src/plangraph/keeper/store_card_values.py:87`, `src/plangraph/keeper/store_card_questions.py:114`, `src/plangraph/keeper/store_card_questions.py:117`, `src/plangraph/keeper/oversight.py::r5_windows`).
- **Q1. What should the automated outcome authorize?** Options are recording the answer only or also applying downstream actions under a separately approved policy. Default to answer and auditable resolution. Keep downstream approvals at their existing entry points.
- **Q2. What sweep cadence and manual-answer precedence apply?** Options are bounded recurring scans with catch-up on restart, or waking at the next deadline plus reconciliation. Default to recurring scans and catch-up with an approved interval. When an owner answer races the deadline action, the first valid committed resolution wins.
- **Q3. How are workflow-linked questions handled?** Options are to leave Temporal in charge or explicitly hand a cohort over with one timer owner. Default to Temporal for questions with workflow execution ownership or unclear ownership. Keeper only sweeps proven owner questions.
- **Q4. Should timeout also transition the linked item row?** Options are to project resolution from the linked question row or to add a separately scoped native transaction that also changes item state. Default to projection. The existing API updates the question, answer and event atomically. It does not mutate `items.state` (`src/plangraph/keeper/store_card_questions.py:123`, `src/plangraph/keeper/store_card_questions.py:130`, `src/plangraph/keeper/store_card_questions.py:135`).
- **Q5. May options or defaults be edited while an owner question is open?** Options are an immutable opened option set, with amendments opening a successor question, or versioned edits backed by a new compare-and-set contract. Default to an immutable opened set. Use the stored operational default and deadline. An owner item/row mismatch or unknown history requires manual resolution. Do not enable sweeping on a cohort where live option edits cannot be fenced by the owner writer contract.


## State and ownership

Keeper owns question identity, option choices, default, exact deadline and the answer. The Rust sweep selects due candidates from committed owner-item and question data. Before invocation, take the existing keeper request lock and recheck the question's ID, key, configured project eligibility, owner kind and operator flag, absence of workflow ownership and valid stable default against the current row. Keep the lock through the existing answer handler so a concurrent keeper request cannot change eligibility between that check and the transaction. The sweep does not write answers or duplicate the answer transaction. Keep the linked row's open choice/default snapshot stable until resolution. The server rechecks each accepted timeout in the existing transaction. Its open-state conditional write makes a resolution single-winner across parallel loops, manual answers and retries. On conflict or a lost reply, read back the recorded answer. A restart picks up unresolved due rows in deadline/key order. One failed candidate does not prevent the rest of a bounded pass. Reflect resolved state through the owner queue's join, and retain an overdue finding for owner cases the sweep cannot resolve (`src/plangraph/keeper/store_card_questions.py::_answer_question`, `src/plangraph/inbox/routes.py::_list`, `src/plangraph/keeper/oversight.py::r5_windows`).


## Call paths

Declare `mod question_deadline;` in `refresh_preview/daemon.rs`, with its file under `refresh_preview/daemon/`. Schedule an in-process Rust pass after native keeper readiness and stop it with the daemon. Preview and scheduled apply share the Rust candidate selector and configured project allowlist. An absent allowlist grants no work (`rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve`, `src/plangraph/keeper/timing.py::lock_scope`).

Invoke the existing `POST /v1/answer_question` handler in process through `inbox.routes.write`, using the daemon's trusted `server.system` principal, a checked `question_id`, and `source: "question_timeout"` without answer text. This principal has system-wide authority. The Rust scheduler enforces project and owner-item eligibility under the request lock and never accepts a caller-supplied candidate or exposes the system principal. The existing transaction still enforces source, role, deadline, risk and open state. The worker scope check only applies to principals with `worker_scope`, and the phase-worker role cannot perform this timeout as a system principal. A router records the manual answer through the ordinary HTTP door. Leave the Temporal request, transport authentication and Python source unchanged (`src/plangraph/keeper/api.py:633`, `src/plangraph/keeper/auth.py:27`, `src/plangraph/keeper/auth.py:50`, `src/plangraph/keeper/worker_policy.py:59`, `src/plangraph/keeper/store_card_questions.py:91`, `src/plangraph/inbox/routes.py::write`, `rust/worker/NEEDS_INPUT.md:35`).


## Reuse

Reuse the existing answer route, role and deadline gate, transaction, answer and resolution event, and overdue finding. Keep `store_card_questions.py` read-only. D-7207 and D-7358 supply no Python budget here. Depend on DATA-REPO-INTO-KEEPER for stable owner choice/open-question identity and page projection. Complete the sweep before RIN-LEDGER-ARCHIVE-FLIP archives the old queue.


## Tests

- `scheduled_sweep_answers_due_owner_question_once` drives the real sweep with a fixed clock before and at the boundary, a missed tick and a restart. Assert one answer and one resolution event, the projected owner queue state, and the unchanged linked item state under the default selected in Q4. Base keeper only reports an overdue finding for this owner path.
- `owner_only_and_temporal_questions_are_not_defaulted_by_sweep` drives the same schedule with a risk-tagged, missing-default, invalid-default and a workflow-linked question. Verify only the appropriate owner finding and no new answer.
- `owner_answer_and_timeout_race_commit_one_resolution` drives POST /v1/answer_question for both callers with candidate state change, competing scheduler and write failure. Include an otherwise eligible owner question outside the configured project allowlist and a question that gains a workflow owner before the guarded invocation. Both remain open. Verify the committed winner and subsequent projection.

## Non-goals

A second owner inbox, a timeout for risk-tagged questions, a duplicate Temporal timer, and downstream approvals inferred from timeout.

## Acceptance

Run the card check. A timed synthetic owner question resolves once via the supported keeper path, an owner-required overdue question remains open, and the authenticated page reflects both outcomes across a restart.
