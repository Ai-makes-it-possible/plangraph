# WEB-QUESTIONS-MORE-OPTIONS

- plan_source. keeper item plangraph:WEB-QUESTIONS-MORE-OPTIONS. Source digest SHA-256 1b625ecbde256bbde526a1fe7840f1c5d5ccf4976b833cd04e0e7c4bfd9664c4 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 553eaf5da316686218e01ab36dfdc5f9043f6db39eb4df4b5d179a324802944b
- tree SHA-256. 1f5dde71b207462f36b49e22f231017390db2f04cd1d79ba628ee28a7f5ab5ee
- evidence_after_deploy. On the live page one question is put off to a day and one gets a request for information; `plangraph owner answers` shows the second, and both questions are still open in the plan.

## Dispatch prerequisites

- Item plangraph:OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF
- Held at dispatch false

## Objective

On every question the owner can choose among up to six options, several at once where the question says so, or answer "Later, remind me on" a day or "I need more information", which leave it open.

## Decision sources

Built already, only tested here: several answers at once (`owner_web/store.rs::several_answers`, checkboxes in `AnswerForm.tsx:149`, the line `Several answers: yes`), and more than four options (the Keeper takes eight, `item_fields.py:198`; no code limits the page to four). Missing: the two replies that are no answer, and the rule that a question offers every real alternative.

Decided:

1. **Two replies that are no answer**, stored as the question contract of OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF says: the request of `POST answer` and the answer body get optional `reply` (`later`, `more`) and `until` (day). A row without `reply` is an answer, so an option or saved answer called `x-later` or anything else keeps its meaning. `store::check_choice` takes a reply on every item that `check_open` takes, with no options; `later` needs a day after today (UTC), `more` a non-empty `text`.
2. **Routing and reading.** `later` is sent to `owner-log`, gets no pass line, and `plangraph owner answers` neither lists it nor takes it (`--take` says `put off until DAY`). `more` is sent to the asker like an answer; `owner answers` prints it as `more information asked: TEXT`. The pass line needs no marker: it only points at the message.
3. **On the page.** Both are buttons below the options: "Later, remind me on …" opens a date field, "I need more information …" opens a text field. While the day is ahead the question stands under "Yours later" with "Reminds you on DAY"; from that day it is in "Waiting for your answer" again with "You asked to be reminded". After a request it stands under "Yours later" with "You asked: …" until the item's question changes (`item_changed`), then it waits again. In both returns the form saves again. The menu number follows, since it is `sections(..).waiting.length` (`App.tsx`).
4. **Not an answer.** Neither appears as "Answered" or in History.
5. **Six.** `skills/keeper-item/SKILL.md` asks for two to six options and every real alternative, not only yes and no. The Keeper's limit stays eight, so no open item breaks and no Python changes.

## State and ownership

The saved answer row is the only state; a later answer replaces it through the existing `replaces` chain. No timer: the page compares the day with its clock. The item stays open and unchanged.

## Call paths

- E1. `POST /next/api/answer` -> `requests.rs::answer` -> `store::check_choice`, and the delivery pass.
- E2. The page Questions: `model/questions.ts::sections`, `pages/AnswerForm.tsx`, `pages/QuestionsPage.tsx`, `model/history.ts`.

## Reuse

The answer chain, `check_choice`, `sections`, the existing answer form and its draft. No new route.

## Tests

- X1. E1, changed. cargo target plangraph-cli::owner_web::words::a_later_reply_needs_a_day_ahead. Asserts B1's accepted and refused days, and that a legacy row and an option called `x-later` are answers.
- X2. E1, changed. cargo target plangraph-cli::owner_web::words::a_request_for_information_needs_words_and_stands_alone. Asserts B1's refusal of an empty text and of a second option.
- X3. E1, changed. cargo target plangraph-cli::owner_web::deliver::a_later_reply_is_not_sent_and_a_request_is. Asserts B2's recipient, the `owner answers` listing and take of both, and the pass lines.

The page. Failing today: `ui/src/model/questions.test.ts` "a question put off comes back on its day" and "a request for information leaves the question open"; `ui/tests/later.spec.ts` "puts a question off and asks for more information" and "saves again when the day has come or the question changed, and neither reply is in History". Kept, already passing and only pinned: `ui/tests/questions.spec.ts` "six options, several at once".

## Non-goals

No reminder message outside the page, no change of the Keeper's option limit, no new field of an item, no change of History beyond leaving the two out. An older program reports a reply row as written by a newer one.

Not covered: refusing a seventh option when a question is filed; that belongs to the `owner ask` form of OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT, which has no specification in this batch.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The two replies are saved on any open question and refused when incomplete. | X1 X2 |
| B2 | E1 | The request reaches the asker; the reminder does not. | X3 |
| B3 | E2 | A question put off returns on its day; an asked question stays open and returns when it changed; six options and several answers work; the keeper skill asks for every real alternative. | judged E2: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
