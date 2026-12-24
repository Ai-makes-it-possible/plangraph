# OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF

- plan_source. keeper item plangraph:OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF. Source digest SHA-256 c1cd15d27e66e1857b3cec4487230d17c585d1a221e0f1b58ffe8d90b8cb14e2 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 6d53be89496ccf891a5e786a242e6ecfb79ef015c353a277fdb53cf9228947c7
- tree SHA-256. 450ed0f92a00c33c564aecf57395ff4cd570d5d24baededf20816cf2ad8eda6f
- evidence_after_deploy. One real answer shows saved, delivered to NAME and taken on the page without a hand. Then the attended session disables and removes `fleet-bus-claude-wake.timer`, its service and its files.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A saved answer or a finished task reaches the session that asked by itself, and the page shows how far it got.

## Decision sources

The owner's answer is the keeper message row in effect (`owner_web/store.rs::counting`). Nothing types into a session's screen (way A, pass events, decided 2026-12-24). The old branch `codex/batch-ui-wake` is not used.

Decided:

- **Who asked.** The role in the line `Asked by: <role>` of the item's description (OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT writes it); without that line, `Config::receiver(key)`. A role name is letters, digits, `.` and `-` (`owner_web/mod.rs::is_principal`); anything else falls back to the receiver.
- **Finished task.** A task marked done on the page is an answer with the option `done`; it goes the same way.
- **Blocked asker.** The item has a non-empty `choices.blocks`. Then the urgent file is written too.
- **Pass folder.** `pass_dir` in `owner-web.toml`, default `~/.local/state/plangraph/pass`. Per role: `ROLE.events` (append-only, one JSON object per line), `ROLE.seen` (byte offset read so far; it exists once the role has a pass), `ROLE.urgent` (present means wake now). The old scripts' files are not read; at rollout the attended session points the running passes at the commands below.
- **The commands that replace `run.sh` and `wait.sh`.** `plangraph pass run --role ROLE` prints the lines after the seen offset, then moves it to the end of the last full line and removes the urgent file. `plangraph pass wait --role ROLE [--seconds 1800]` creates `ROLE.seen` if missing and returns when the time is over (exit 3) or within 5 seconds of an urgent file (exit 0). Both take `--dir DIR`, default as above. A successor with the same role name reads from the same offset.
- **The line** is `{"seq", "key", "at", "read": "plangraph owner answers --key KEY"}`. It never holds option ids, labels or text.
- **Delay.** A thread of `plangraph owner serve` runs `deliver::pass(now)` every 30 seconds. It appends the line for each answer in effect whose `at` is at least 5 minutes old and whose `seq` no line of that role holds. A change inside the 5 minutes replaces the row, so only the last one is sent. The events file is the only memory; a restart sends nothing twice.
- **Overseer lines.** `overseer` in `owner-web.toml`, default `overseer`. One line `{"seq","key","role","why"}` goes into the overseer's events file, once per `seq` and `why`: `no pass wait` when the asker has no `ROLE.seen`, and `not taken` when the offset has not passed the line 35 minutes after it was written.

## State and ownership

The service owns appends to `*.events` and creates `*.urgent`; the pass commands own `*.seen` and remove `*.urgent`. Appends and the offset write use `crate::atomic` (lock, then write). A torn last line is not read and not counted as seen. A keeper read that fails skips the pass.

## Call paths

- E1. `plangraph owner serve` -> `serve.rs::serve` -> the delivery thread.
- E2. `plangraph pass run|wait` -> `pass::run`, dispatched beside `owner` in `main.rs:334`.
- E3. `GET /next/api/state` -> `requests.rs::state`: each answer also gets `role`, `handed` (time or null) and `taken` (bool).
- E4. The page Questions shows one of `Saved`, `Delivered to NAME`, `Taken by NAME` from those fields (`AnswerForm.tsx:103`, `QuestionsPage.tsx:122`). `delivery` of the keeper message stays in the reply and counts as taken too.

## Reuse

`store::in_effect`, `Config::receiver`, `crate::atomic::lock` and `atomic::write`, the line reader shape of `state_shadow/wake.rs::urgent_rows`. No second answer store, no keeper schema change, no shell file.

## Tests

- X1. E1, changed. cargo target plangraph-cli::owner_web::deliver::a_change_within_five_minutes_sends_once. Asserts B1's single line with the last answer's seq.
- X2. E1, changed. cargo target plangraph-cli::owner_web::deliver::no_event_holds_the_answer_text. Asserts B1's line fields.
- X3. E2, changed. cargo target plangraph-cli::pass_cmd::a_successor_of_the_role_reads_the_line_once. Asserts B2's read and seen offset.
- X4. E2, changed. cargo target plangraph-cli::pass_cmd::an_urgent_file_ends_the_wait_within_five_seconds. Asserts B2's early return.
- X5. E1, changed. cargo target plangraph-cli::owner_web::deliver::a_blocking_question_writes_the_urgent_file. Asserts B1's urgent file.
- X6. E1, changed. cargo target plangraph-cli::owner_web::deliver::a_role_without_a_wait_raises_one_overseer_line. Asserts B3's line, once over two passes.
- X7. E1, changed. cargo target plangraph-cli::owner_web::deliver::an_answer_not_taken_after_35_minutes_raises_one_overseer_line. Asserts B3's line, once.
- X8. E3, changed. cargo target plangraph-cli::owner_web::deliver::the_state_reply_says_saved_delivered_and_taken. Asserts B4's three states.

The page: `ui/tests/questions.spec.ts` gets the test "a saved answer says delivered and then taken", which fails today.

## Non-goals

No typing into a screen, no timer that wakes Claude, no change of how an answer is saved, no change of `fleet-msg`, no answer text anywhere outside the keeper.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One line per answer reaches the asking role after 5 minutes, urgent when blocked, without the words. | X1 X2 X5 |
| B2 | E2 | The session or its successor reads the line; an urgent one ends the wait. | X3 X4 |
| B3 | E1 | An asker without a pass, or one that does not take it, gives the overseer one line. | X6 X7 |
| B4 | E3 E4 | The page shows saved, delivered to NAME, taken. | X8<br>judged E4: the check format takes no TypeScript test / the named test of `ui/tests/questions.spec.ts` passes / `npm --prefix ui run check` |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
