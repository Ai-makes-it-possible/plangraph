# OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF

- plan_source. keeper item plangraph:OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF. Source digest SHA-256 c1cd15d27e66e1857b3cec4487230d17c585d1a221e0f1b58ffe8d90b8cb14e2 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. ed778562bb6d48bd294f8d49899535d7548d254eaf46e4423ca94089880a17c4
- tree SHA-256. 04d7445139f6e900784667cb160e9393f70eb76fe11f688c7fd37eb381bc9dcb
- evidence_after_deploy. One real answer shows saved, delivered to NAME and taken on the page without a hand. Then the attended session disables and removes `fleet-bus-claude-wake.timer`, its service and its files.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A saved answer or a finished task reaches the session that asked by itself, and the page shows how far it got.

## Decision sources

The owner's answer is the Keeper message row in effect (`owner_web/store.rs::counting`). The Keeper lets only its addressee acknowledge it (`src/plangraph/keeper/store_messages.py::ack_message`), and `plangraph owner answers --take` already does so. Nothing types into a session's screen (way A, pass events, 2026-12-24).

Decided, **the question contract of the owner flow** (OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT and WEB-QUESTIONS-MORE-OPTIONS follow it; card questions are QUESTION-ONE-CONTRACT):

- **Identity.** A question to the owner is one plan item, named by its key. An answer is the message in effect for that key, bound to the item's epoch and question digest.
- **Asker and acknowledgement.** The asker is the Keeper principal in the item's line `Asked by: <principal>`, else `Config::receiver(key)`. The service sends the answer `to` the asker (today `requests.rs::answer` sends to the receiver). **Taken** is `delivery: confirmed` of that message, set only by the asker's `plangraph owner answers --take SEQ`.
- **Replies that are no answer.** The answer body gets an optional field `reply`, `later` or `more`, with no options. A row without it is an answer, so every existing option id keeps its meaning. `later` is sent to `owner-log` and reaches no asker; `more` goes to the asker like an answer. WEB-QUESTIONS-MORE-OPTIONS builds both.

Decided, delivery:

- **Finished task.** A task marked done on the page is an answer with the option `done`.
- **Pass folder** (`pass_dir` in `owner-web.toml`, default `~/.local/state/plangraph/pass`), per principal: `NAME.events` (append-only lines), `NAME.alive` (touched by each pass command), `NAME.woken` (highest number that ended a wait).
- **The line** is `{"seq","key","at","urgent","read":"plangraph owner answers --take SEQ"}`, never the answer's words. `urgent` is true when the item has a `choices.blocks`. It replaces the item's urgent file, so one append cannot be half done.
- **Service.** A thread of `owner serve` runs every 30 seconds and appends a line for each unacknowledged answer in effect that is 5 minutes old and whose `seq` the asker's file does not hold. A change inside 5 minutes sends only the last one. The file is the only memory.
- **`plangraph pass run --role NAME`** prints the lines whose answer is still in effect and unacknowledged, asking the Keeper under the caller's profile. Printing marks nothing, so a killed session, a successor and a session back after a long absence get them again. `owner_web/mod.rs` gives `pass.rs` the numbers still open through one crate function; no type of the store leaves `owner_web`.
- **`plangraph pass wait --role NAME [--seconds 1800]`** returns 0 within 5 seconds of an urgent line above `NAME.woken`, after writing that number; else 3 when the time is over.
- **Overseer** (`overseer` in `owner-web.toml`): one line per `seq` and cause into its events file, `no pass` when the asker has no `NAME.alive`, `not taken` when still unacknowledged 35 minutes after the line.

## State and ownership

The Keeper owns answer and acknowledgement. The service appends to `*.events` (`crate::atomic` lock); the pass commands own `*.alive` and `*.woken`. A torn last line is not read. A failed Keeper read skips the service's pass and makes `pass run` exit 1.

## Call paths

- E1. `plangraph owner serve` -> `serve.rs::serve` -> the delivery thread, and `requests.rs::answer` for the recipient.
- E2. `plangraph pass run|wait` -> `pass::run`, dispatched beside `owner` in `main.rs`.
- E3. `GET /next/api/state` -> `requests.rs::state`: each answer also gets `role` (the message's `to`), `handed` (time of its line or null) and `taken`.
- E4. The page Questions shows `Saved`, `Delivered to NAME` or `Taken by NAME` from those fields.

## Reuse

`store::in_effect`, `Config::receiver`, the message acknowledgement, `crate::atomic::lock`. No second answer store, no Keeper change, no shell file.

## Tests

- X1. E1, changed. cargo target plangraph-cli::owner_web::deliver::a_change_within_five_minutes_sends_once. Asserts B1's single line with the last number.
- X2. E1, changed. cargo target plangraph-cli::owner_web::deliver::no_event_holds_the_answer_text. Asserts B1's line fields.
- X3. E2, changed. cargo target plangraph-cli::pass_cmd::an_untaken_answer_is_listed_again_until_taken. Asserts B2's listing: a read that was cut off, a successor and a late return list it; after the take none does.
- X4. E2, changed. cargo target plangraph-cli::pass_cmd::an_urgent_line_ends_the_wait_once. Asserts B2's return within five seconds, also for a line written while no wait ran.
- X5. E1, changed. cargo target plangraph-cli::owner_web::deliver::a_blocking_question_makes_an_urgent_line. Asserts B1's mark.
- X6. E1, changed. cargo target plangraph-cli::owner_web::deliver::a_role_without_a_pass_raises_one_overseer_line. Asserts B3's missing pass, once over two runs.
- X7. E1, changed. cargo target plangraph-cli::owner_web::deliver::an_answer_not_taken_after_35_minutes_raises_one_overseer_line. Asserts B3's untaken answer.
- X8. E3, changed. cargo target plangraph-cli::owner_web::deliver::the_state_reply_says_saved_delivered_and_taken. Asserts B4's three words.
- X9. E1, changed. cargo target plangraph-cli::owner_web::deliver::only_the_asker_takes_the_answer. Asserts B5's recipient with two roles: the receiver's take is refused, the asker's confirms.

The page: `ui/tests/questions.spec.ts` gets "a saved answer says delivered and then taken", which fails today.

## Non-goals

No typing into a screen, no timer that wakes Claude, no change of `fleet-msg`, no answer text outside the Keeper.

## Later

Askers on another computer: their pass cannot see the folder, so the overseer gets the line (the item's own limit). Carrying events between computers is its own item.

## Open for the implementer

Which Keeper read `pass run` uses for the acknowledgement. Default: the one of `owner answers`.

Review r1: a prerequisite for the producer of `Asked by` is rejected: the live check works with the configured receiver (`owner_web/mod.rs::Config::receiver`).

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One line per answer after 5 minutes, urgent when blocked, without the words. | X1 X2 X5 |
| B2 | E2 | The session or its successor reads it until taken; an urgent one ends the wait. | X3 X4 |
| B3 | E1 | An asker without a pass, or one that does not take it, gives the overseer one line. | X6 X7 |
| B4 | E3 E4 | The page shows saved, delivered to NAME, taken. | X8<br>judged E4: the check format takes no TypeScript test / the named test of `ui/tests/questions.spec.ts` passes / `npm --prefix ui run check` |
| B5 | E1 | The answer goes to the asker, who alone can take it. | X9 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
