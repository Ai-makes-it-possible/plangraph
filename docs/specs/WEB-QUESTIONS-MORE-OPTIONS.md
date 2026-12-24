# WEB-QUESTIONS-MORE-OPTIONS

- plan_source. keeper item plangraph:WEB-QUESTIONS-MORE-OPTIONS. Source digest SHA-256 1b625ecbde256bbde526a1fe7840f1c5d5ccf4976b833cd04e0e7c4bfd9664c4 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 9c3ea7987964291c7cd8c39566277a2a87f37e50014008a12dba2eb29c093c14
- tree SHA-256. 5bf29f01e2a8a21469fee8aa7bd0a7ee4d2ed4881264a2b55d1893f9108adace
- evidence_after_deploy. On the live page one question is put off to a day and one gets a request for information; `plangraph owner answers` shows the second, and both questions are still open in the plan.

## Dispatch prerequisites

- Item plangraph:OWNER-ANSWER-REACHES-THE-AGENT-BY-ITSELF
- Item plangraph:OWNER-QUESTIONS-TASKS-DECISIONS-NEVER-ONLY-IN-A-CHAT
- Held at dispatch false

## Objective

On every question the owner can choose among up to six options, several at once where the question says so, or answer "Later, remind me on" a day or "I need more information", which leave it open.

## Decision sources

Built already, only tested here: several answers at once (`owner_web/store.rs::several_answers`, checkboxes in `AnswerForm.tsx:149`, the line `Several answers: yes`), and more than four options (the Keeper takes eight, `item_fields.py:198`; no code limits the page to four). Missing: the two replies that are no answer, and the rule that a question offers every real alternative.

Decided:

1. **Two reserved option ids** in the saved answer, so the stored body keeps version 1: `x-later` with the day `YYYY-MM-DD` as `text`, and `x-more` with the request as `text`. Each is the only option of its answer. `store::check_choice` takes them on every item that `check_open` takes, refuses a day that is not after today (UTC) or not a day, and refuses an empty request. `words` labels them `Later` and `More information`. `plangraph owner ask` refuses a form whose option id starts with `x-`.
2. **Delivery.** `x-later` is not sent to the asker (`owner_web/deliver.rs` skips it). `x-more` is sent like an answer; its line says `more information asked`.
3. **On the page.** Both are buttons below the options: "Later, remind me on …" opens a date field, "I need more information …" opens a text field. While the day is ahead the question stands under "Yours later" with "Reminds you on DAY"; from that day it is in "Waiting for your answer" again with "You asked to be reminded". After a request it stands under "Yours later" with "You asked: …" until the item's question changes (`item_changed`), then it waits again. The menu number follows, since it is `sections(..).waiting.length` (`App.tsx:114`).
4. **Not an answer.** Neither appears as "Answered" or in History.
5. **Six.** The form for questions allows two to six options and asks for every real alternative, not only yes and no. The Keeper's limit stays eight, so no open item breaks and no Python changes.

## State and ownership

The saved answer row is the only state; a later answer replaces it through the existing `replaces` chain. No timer: the page compares the day with its clock. The item stays open and unchanged.

## Call paths

- E1. `POST /next/api/answer` -> `requests.rs::answer` -> `store::check_choice`, and the delivery pass.
- E2. The page Questions: `model/questions.ts::sections`, `pages/AnswerForm.tsx`, `pages/QuestionsPage.tsx`, `model/history.ts`.
- E3. `plangraph owner ask` (`owner_web/ask.rs`).

## Reuse

The answer chain, `check_choice`, `sections`, the existing answer form and its draft. No new route, no new body field.

## Tests

- X1. E1, changed. cargo target plangraph-cli::owner_web::words::a_later_reply_needs_a_day_ahead. Asserts B1's accepted and refused days.
- X2. E1, changed. cargo target plangraph-cli::owner_web::words::a_request_for_information_needs_words_and_stands_alone. Asserts B1's refusal of an empty text and of a second option.
- X3. E1, changed. cargo target plangraph-cli::owner_web::deliver::a_later_reply_is_not_sent_and_a_request_is. Asserts B2's delivery.
- X4. E3, changed. cargo target plangraph-cli::owner_ask::a_form_with_seven_options_or_a_reserved_id_is_refused. Asserts B4's refusal.

The page, each failing today: `ui/src/model/questions.test.ts` "a question put off comes back on its day" and "a request for information leaves the question open"; `ui/tests/later.spec.ts` "puts a question off and asks for more information"; `ui/tests/questions.spec.ts` "six options, several at once".

## Non-goals

No reminder message outside the page, no change of the Keeper's option limit, no new field of an item, no change of History beyond leaving the two out.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The two replies are saved on any open question and refused when incomplete. | X1 X2 |
| B2 | E1 | The request reaches the asker; the reminder does not. | X3 |
| B3 | E2 | A question put off returns on its day; an asked question stays open and returns when it changed; six options and several answers work. | judged E2: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |
| B4 | E3 | A form with more than six options or an `x-` id is refused, and the skill asks for every real alternative. | X4 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
