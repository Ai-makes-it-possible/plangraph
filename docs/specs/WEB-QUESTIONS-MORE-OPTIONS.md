# WEB-QUESTIONS-MORE-OPTIONS

- plan_source: keeper item `plangraph:WEB-QUESTIONS-MORE-OPTIONS`, batch brief ui-13
- extends: PG-ANSWER-UI (who may write, `request_id`, `replaces`, `shown`, the chain rule, rows that cannot be read)
- evidence_after_deploy: one reminder that comes back on its day, and one request for information that the receiver of the project took.

## Objective

A question or a task of the owner takes as many options as the keeper holds, and has two ways out that are not answers: later, or "tell me more".

## Rules

- M1 The keeper takes 8 options. The page and the service show and take all of them; with `Several answers: yes` several at once, also at a width of 390.
- M2 Below every open question and task: "Later, remind me on <day>" and "I need more information: <text>". Neither is an answer: the item stays open and waits for the owner, `answers` does not change, nothing counts it as answered.
- M3 Each is a row of its own kind with a `trace_id` of its own, `owner-later` and `owner-more`, in a chain per item as answers are. A program of before this rule reads `owner-answer` and `owner-order` only, so it reports neither as unreadable.
- M4 A reminder holds a date `day`, the calendar day as the browser gives it in the owner's time zone. A reminder holds for every open item, also one that does not wait for an answer. Until that day the page lists the item under "Later" with its day and does not count it in the menu; on that day it is back where it stood. An empty `day` takes it back. An answer ends it, by reading: a reminder with a lower number than the answer in effect does not count, and nothing more is written. In an open page the day turns within a minute of the local midnight.
- M5 A deadline of the item that falls before the chosen day is said beside the choice before saving, with the default that then applies.
- M6 A request for information holds its words and the question it was about. The row names them `words`, not `text`, which a script that types the `text` of any row does not read. Its keeper message is addressed to the receiver of the project, as an answer is, and `plangraph owner answers --take SEQ` prints and acknowledges it. Nothing sends it to a session: `plangraph owner answers` lists the open ones, neither taken nor taken back, with key and number, in JSON under `requests` and never under `answers`.
- M7 Until it is taken the page says "The request is saved and waits until a session of the project reads it; nobody is told by itself." The page shows "You asked for more information on <time>" until the item's title, description or choices differ from then, after that "The text was changed since".
- M8 A request can be taken back, with empty words, also after its question has closed; then the page offers nothing but the take-back, also of a reminder. The page adds "The agent may have read it already.", since a session may have read the keeper message without taking it.
- M9 A request that the page cannot read is named, its number is what a new one replaces, and no older one is shown in its place. `plangraph owner answers --json` lists it under `unreadable` with `"request": true`.
- M10 A reminder or request whose outcome is not known is kept in its tab for the viewer and the item until it is known. Meanwhile the page sends no new one and offers to send the kept one again, unchanged. A 404 says that this is not switched on yet; the words stay in their field.

## Requests

- `POST /next/api/later` `{request_id, key, day, replaces}`; `day` is `YYYY-MM-DD` or empty. 422 for a day that is none, or an item that takes no answer.
- `POST /next/api/more` `{request_id, key, text, replaces, shown}`; a text that is not blank, at most as an answer's. `shown` as for an answer: 409 `changed` when the question differs. An empty text takes back the request in effect; 422 when there is none.
- `GET state` adds `later: {key: {day, at, seq}}` and `asked: {key: {text, login, at, seq, to, delivery, item_changed, taken_at, taken_known}}`; `day` is empty after a take-back. A row that cannot be read is `{seq, unreadable: true}` there, a request taken back `{seq, withdrawn: true}`.

## Tests

Six long options, several chosen, through service and page at 390; both rows leave `answers` and the counts alone; the reading code of before sees neither; a reminder leaves the menu and returns on its day; a request for information is printed and taken by its number.

## Non-goals

Reminding an agent of a later day, and a list of past requests (the History of the item is point 3 of the batch).
