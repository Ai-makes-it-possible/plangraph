# PG-PROJECT-PRIORITY

- plan_source: keeper item `plangraph:PG-PROJECT-PRIORITY`, read 2026-12-22 12.47 UTC
- base commit: 89a16b692
- card SHA-256: 0657faa110c0d708d9fee61b532f0dc59bd2e21bdb9e98ae0af340d9b62cbbd5
- tree SHA-256: a20ae0a80d546e096665afbbda0f27dc2e682198f3009cc459d01db6aad7a687
- evidence_after_deploy: the message number of one order the owner saved at `/next/`, and the output of `plangraph owner order` in an agent session that shows the same order.

## Objective

The owner sorts the projects in the project list of the new interface. The order is stored in the keeper and every agent reads the same order with one command.

## Decision sources

D-1126 (a): agents read the order, only a human changes it. D-7481: the save through the owner's login, with name, time and undo, is that human approval. D-7480: writes go through the keeper.

## State and ownership

The order is the newest `owner-order` message of the principal `owner-web` (spec `PG-ANSWER-UI`, sections State and Call paths). That item owns the store, the checks, the undo and the read command. This item owns the page part and the text that tells agents to read the order.

This item owns `ui/src/data/owner.ts` with the functions for reading, answers, order and undo, and their contract tests. `WEB-NEXT-QUESTIONS` uses it and is built after it. Both need the new interface of `WEB-NEXT-SHELL` on their base; TypeScript below `ui/` is allowed by D-7467, whose line in `tools/new_code_decisions_index.txt` is on main since #1632.

An order lists project keys, first is most important. A project that is not in the list comes after the listed ones, by name. A listed project without items is kept in the store and not drawn.

## Call paths

- E1 `ui/src/data/owner.ts::loadOwnerState` reads `GET /next/api/state`. Missing, broken or refused: the page shows the start order of the plan data, or the last order that it has read, and no edit control, with one line that says why.
- E2 `ui/src/pages/ProjectList.tsx` sorts its open projects by the order. The finished projects stay in their own part.
- E3 with `can_write` the list has a button "Change order". It opens an edit mode: drag by a handle, and per row the buttons "Up" and "Down" that work by keyboard and on a phone. "Save" and "Cancel" stand above the list. Outside the edit mode nothing can be moved by accident. A move changes the full saved order: projects that are not drawn keep their place relative to their neighbours, and they are part of what is sent.
- E4 "Save" calls `ui/src/data/owner.ts::saveOrder` with a fresh `request_id` and the `seq` that the page has read. "Saved, <name>, <time>" appears only for `saved: true`. For `saved: false` the page says "Not saved" with the reason and keeps the new order in the edit mode. For `unknown: true` it says "Not confirmed yet" and repeats the identical request with the same `request_id` up to 3 times. Any change of the draft gets a new `request_id`.
- E5 on 409 the page shows the order that is in force now, says who saved it and when, and asks whether to apply his order anyway. A yes is a new request with a new `request_id` and the number that is shown.
- E6 "Undo" is offered while `can_undo` is true, and shows the former order after the read back.
- E7 the page reads the state again when the window gets the focus and every 60 seconds outside the edit mode. An answer with a lower number than the last saved one is ignored.
- E8 `skills/router-core/SKILL.md` and `skills/plangraph-spawn/SKILL.md` name `plangraph owner order` as the source of the project order, in one sentence each.

## Reuse

The page frame, `loadFile` and the note component of the React interface (`ui/src/data/load.ts`, `ui/src/shell/Note.tsx`). No library for dragging: pointer events on the handle are enough for one list.

## Tests

- T1 `ui/src/model/order.test.ts`: listed projects first, the rest by name, unknown and finished projects, move up and down at both ends, hidden projects between two visible ones stay in the list that is sent.
- T2 `ui/tests/order.spec.ts` against a stub of the four paths: save by pointer, by keyboard and at 390x844; "Saved" only after the answer; "Not saved" keeps the edit; conflict; undo; a second browser context shows the new order after its next read; without `can_write` there is neither edit nor undo; state missing or broken; a refresh by focus and by time leaves an open edit as it is; the content of every POST is compared, not only the picture.
- T3 the read command, the refusal of other tokens and the undo as an event are tests of `PG-ANSWER-UI` (T4, T6, T7).

## Non-goals

- The use of the order by the feeder and by placement: a follow-up item of the scheduler, because it changes what starts next.
- A keeper MCP tool: the MCP server is Python and frozen (D-7207). Agents read the order with the command, which checks the sender of every row. A session with a keeper profile of role router, l1, worker or reader can use it; a run token cannot read messages, so a run gets the order in its brief. The raw rows of `GET /v1/messages?trace_id=owner-order` are not checked and are not the way to read it; the MCP tool is part of `RT-P6-RUST-KEEPER`, which names it.

## Acceptance

T1 and T2 pass with `npm test` and `npm run test:browser` in `ui/`. Live: the owner saves an order and an agent's command shows it.

## Review r1

GPT 6.2 high, 2026-12-22, 6 points, all taken in.
