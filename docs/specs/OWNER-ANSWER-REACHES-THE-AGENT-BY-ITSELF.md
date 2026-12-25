# OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF

- plan_source. keeper item plangraph:OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF, as the writer brief words it; way A, pass events (decided by the overseer).
- base commit. 2da532e35260fb232012de86c576f88d86fcc763
- card SHA-256. 980f4b17a5588375efa7ac74032ce7ed84a8f6769015acce6cc3679c31919634
- tree SHA-256. 4c9ab39f764fde6fb72e53c7a8245315f82eda875d2cc85bdcac99e38eec0c4c
- evidence_after_deploy. One real answer shows saved, delivered to NAME and taken at TIME on the page without a hand.

## Objective

A saved answer or a finished task reaches the session that asked by itself, within minutes, and the page shows how far it got. Nothing types into a session's screen and no text of an answer leaves the Keeper.

## Decision sources

- The answer in effect is `owner_web/store.rs::in_effect` over the `owner-answer` messages. A finished task is such an answer with the option `done`. The service has no undo of an answer: a change is a new save. The undo of the project order is about no asking session and sends nothing.
- **Who asked.** The item's field `owner`, without the counter after the last `-` (`pg_worker_core::turn_budget::role`). It is missing when the field is empty, is `owner` or `operator`, or is no role name; then the line goes to the overseer's role (`overseer_role` in `owner-web.toml`, default `overseer`).
- **Blocked.** The item's `choices.blocks` names what waits (it is there and does not start with `nothing`); without that field, the item's `unblocks` is not empty. Then the urgent file is written too, unless the role has that line there, has it taken or has seen it.
- **Pass folder**, the files of `run.sh` and `wait.sh`: `ROLE.events`, `ROLE.seen` (number of lines seen), `ROLE.urgent`, `ROLE.lock`. Its default is `pass` below the state folder of plangraph. A role can be reached when one of `ROLE.events`, `ROLE.seen` or `ROLE.lock` is in the folder.
- **Delivery.** Every 30 seconds the service looks at the answers in effect. 5 minutes after the time of a save it appends one line with the key, the number of the save and `read it with: plangraph owner answers --key KEY`. A change inside the 5 minutes is a later save, so only the last one is sent.
- **State and restart.** `owner-web.sent.json` in the pass folder holds the time of the first start and what was sent; the Keeper holds the rest. Saves whose 5 minutes had ended at that first start are not sent. A line is appended only when no line of the file says the same.
- **Taken** is the seen mark of the role at or past the line; a mark past the end of the events file counts as none. Not taken 35 minutes after delivery: one line to the overseer's role. A role that cannot be reached: the overseer gets the line at the delivery, with the reason.

## State and ownership

The Keeper owns the answers. The service appends to `ROLE.events` and `ROLE.urgent` and owns `owner-web.sent.json`; `plangraph pass wait` owns `ROLE.seen` and `ROLE.lock`. A failed delivery is logged once and tried again; it changes no save.

## Call paths

- E1. `plangraph pass run|wait|note` -> `pass::run`.
- E2. `plangraph owner serve` -> `serve.rs::serve` -> the delivery thread -> `deliver::Delivery::tick`.
- E3. `GET /next/api/state` for the owner -> `sent` by key: `{seq, state, to, at}` with `state` one of `saved`, `delivered`, `taken`, `overseer`. A saved `POST /next/api/answer` of the owner says `saved`. No new path and no new right.
- E4. The pages Questions and History show these four states at the answer.

## Tests

- X1. E1, `pass_cmd` in `tests/pass_cmd.rs` and the unit tests of `pass`: whole lines after a cut-off write and with two writers, refused names, urgent and the events since the seen mark, the end at the next step, one wait per role, the line of a finished command.
- X2. E2 and E3, `tests/owner_web/deliver.rs`: one line for the last state after 5 minutes and none of the words; urgent for a blocked asker; nothing twice after a restart; the overseer for a role without a pass folder, for no asker and for a line not taken, once each; a failed delivery keeps the save and is tried again; the four states, for the owner only; the running service delivers by itself.
- X3. E4, `ui/src/model/answerWay.test.ts`, `ui/src/data/owner.test.ts` and `ui/tests/delivery.spec.ts` at desktop and phone width.

## Non-goals

No typing into a screen, no carrying of events between computers, no change of `fleet-msg`, no answer text outside the Keeper, no delivery of a request for more information or of a reminder.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| E1 | `plangraph pass` | Behaves as `run.sh` and `wait.sh` on the same files. | X1 |
| E2 | the service | One line reaches the asker or the overseer, once. | X2 |
| E3 | the state | The owner gets the four states. | X2 |
| E4 | the page | The four states stand at the answer. | X3 |

## Dispatch prerequisites

- hold: none
