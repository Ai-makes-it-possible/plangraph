# KEEPER-QUESTION-DEADLINE-SWEEP

- plan_source. Supplied item `plangraph:KEEPER-QUESTION-DEADLINE-SWEEP`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `9f8581950046d622b02cbf243b0053d56a7dae34f1923a31f8c31f70bfefb71a`.
- tree SHA-256. `adc79848e667defd5278acbb7efd1f665012cac2aa7e31798f5c06cd21893082`.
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

- E1. Native keeper startup and scheduled owner deadline sweep. In `refresh_preview/daemon.rs`, declare `mod question_deadline;` with its child under `refresh_preview/daemon/`. Read the operator-owned Rust environment variable `PG_KEEPER_QUESTION_SWEEP_PROJECTS` once at startup. It holds exact, comma-separated keeper project keys. Unset or blank disables the sweep. Reject malformed entries and wildcard tokens, and never broaden to an unlisted project. Preview and apply share that scope. Keep `merge_scan` and the ordinary keeper config unchanged. Deploy the optional variable in a private keeper service drop-in. Schedule only after native readiness and stop with the daemon (`rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve`, `src/plangraph/keeper/config.py:10`, `deploy/systemd/plangraph-keeper.service`).

Under keeper's request lock, revalidate the candidate and invoke the existing in-process inbox dispatcher `inbox.routes.write` with trusted `server.system`, the checked question ID and `source: "question_timeout"`, omitting answer text. The system principal has system-wide authority. The Rust scheduler owns the project and owner eligibility guards. The existing transaction enforces the role, source, deadline, risk and open state. A router's manual `POST /v1/answer_question` still goes through HTTP authorization and the ordinary post-write path. Temporal keeps its existing request (`src/plangraph/keeper/api.py:633`, `src/plangraph/keeper/auth.py:50`, `src/plangraph/keeper/worker_policy.py:59`, `src/plangraph/keeper/store_card_questions.py:93`, `src/plangraph/inbox/routes.py:297`, `rust/worker/NEEDS_INPUT.md:35`).

After any committed timeout, and after exiting the write transaction and releasing the request lock, call the native daemon's existing `publish_snapshot` logic. Refactor that helper within the Rust daemon module to accept the interpreter and server so both the automatic-close pass and the sweep call it. Mark the existing debounced writer, or call the existing synchronous writer with the system principal when there is no debouncer. The inbox dispatcher itself does not perform the HTTP post-write step. Preview and refusal produce no new publication request. If publication fails after commit, retry publication independently of the answer, with startup rebuild as crash recovery. The signed snapshot must show the resolved row without any unrelated write (`src/plangraph/keeper/api.py:183`, `src/plangraph/keeper/api.py:192`, `src/plangraph/keeper/api.py:312`, `src/plangraph/keeper/snapshot_writer.py::mark`, `src/plangraph/keeper/daemon.py:136`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::publish_snapshot`).

Expose `pub(super) fn serve_with(args: &[String], before_run: impl for<'py> FnOnce(&'py Python, &Object<'py>) -> Result<()>) -> i32`. Use `refresh_preview::python::{Python, Object, Result}`, with `Result<()> = std::result::Result<(), String>`. The hook receives the initialized interpreter and the loaded keeper config once before startup. An error flows to the existing native startup error path and exits with status 1 before publication or HTTP. Retain `serve` as the adapter calling `serve_with` with a no-op hook until RIN-LEDGER-ARCHIVE-FLIP supplies its installer. After a successful hook, call DATA-REPO-INTO-KEEPER's `Python::run_keeper_daemon` with that config and the serialized launcher settings. That helper installs and restores the scoped snapshot binding around the existing Python run. RIN-LEDGER-ARCHIVE-FLIP consumes this interface. The sweep uses post-listen readiness for recurring work only (`rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs:67`, `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs:71`, `src/plangraph/keeper/daemon.py:164`).


## Reuse

Reuse the existing answer route, role and deadline gate, transaction, answer and resolution event, and overdue finding. Keep `store_card_questions.py` read-only. D-7207 and D-7358 supply no Python budget here. Depend on DATA-REPO-INTO-KEEPER for stable owner choice/open-question identity and page projection. Complete the sweep before RIN-LEDGER-ARCHIVE-FLIP archives the old queue.


RIN-LEDGER-ARCHIVE-FLIP owns the generated docs-map fragments for this batch and the shared edits to `docs/keeper-operations.md`. Include the mapped documentation and the implementation changes it covers in the same checked landing range. See the scope table in the archive spec.

## Tests

- X1. E1, changed. cargo target keeper_question_deadline::scheduled_sweep_answers_due_owner_question_once. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_question_deadline.rs` (new). Drives the real sweep with a fixed clock before and at the boundary, a missed tick and a restart. Assert one answer and one resolution event and the unchanged linked item state under Q4. Read the published signed snapshot without issuing any other writes. Exercise both debounced and synchronous publication and a publication failure after commit followed by a retry. Base keeper only reports an overdue finding for this owner path.
- X2. E1, changed. cargo target keeper_question_deadline::owner_only_and_temporal_questions_are_not_defaulted_by_sweep. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_question_deadline.rs` (new). Drives the same schedule with a risk-tagged, missing-default, invalid-default and a workflow-linked question. Verify only the appropriate owner finding and no new answer.
- X3. E1, changed. cargo target keeper_question_deadline::owner_answer_and_timeout_race_commit_one_resolution. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/keeper_question_deadline.rs` (new). Races a manual POST /v1/answer_question with the native dispatcher path, including candidate state change, competing scheduler and write failure. Include an otherwise eligible owner question outside the configured project allowlist and a question that gains a workflow owner before the guarded invocation. Both remain open. Exercise unset, blank and wildcard-containing project configuration and verify zero sweep writes. Verify the committed winner and subsequent projection.


## Non-goals

A second owner inbox, a timeout for risk-tagged questions, a duplicate Temporal timer, and downstream approvals inferred from timeout.

## Acceptance

| ID | Entry point | Observable result | Checks |
| --- | --- | --- | --- |
| B1 | E1 | Only an eligible owner timeout can commit, and the published snapshot shows the stored answer. | X1 X2 X3 |

Run the card check. A timed synthetic owner question resolves once via the supported keeper path, an owner-required overdue question remains open, and the authenticated page reflects both outcomes across a restart.
