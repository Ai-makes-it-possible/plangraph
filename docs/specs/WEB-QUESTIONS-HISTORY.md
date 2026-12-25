# WEB-QUESTIONS-HISTORY (the page part)

- plan_source: keeper item `plangraph:WEB-QUESTIONS-HISTORY`; fields that the plan does not hold are the service batch
- decision: the owner, 2026-12-23: "Ensure the questions and task history will also be viewable to see the past"

## Rules

- E1 the page Questions has the parts "Open" and "History" (`#/questions/history`).
- E2 History lists, newest first: every item with the mark `operator` or of kind `question` or `operator_task` that is done or cancelled; every item with an `answer` that no longer waits for the owner; and every answer saved on the page, also of a key that the plan does not hold. A rule is never listed, whatever of this holds for it; the page Questions does not list it under "Answered" either.
- E3 a row has the title, the project in its colour, whether it is a task or a question, the options as the plan has them, what was answered, when, and the state of the item; "Done" and its day are said once.
- E4 an answer saved on the page is the answer. `answer.text` of the item, with its decision number, is shown beside it as "The plan holds: …"; without a saved answer it is "Answer: …". No words are compared: the plan's text is left out only where, spaces aside, it is the one option id that was chosen and no words were added to it. The plan's answer has no field for an option id, so every other pair is shown both. The `note` of the item is named as a note, under the same rule. Leaving out the words leaves out only them: the decision number, who recorded it and when stay, as "The plan holds the same (D-n), recorded by …". The same in a row and in the opened entry. With none of them the row says "The plan does not hold what was answered."
- E5 when is the time of the saved answer, "Answered"; else the time at which the Keeper recorded the answer, "Answered"; else for a cancelled item the time it was cancelled, "Cancelled"; else `done_at`, "Done"; else `updated_at`, "Last changed". A row also says on which day it was asked (`created_at`), and for an answer of the plan who recorded it. The Keeper holds no channel of an answer.
- E6 filters by project and by time (all, 7, 30 and 90 days) and a search over title, key, answer and note. Rows are shown 50 at a time with "Show more".
- E7 a row opens the page of the item, which shows the question as the plan holds it now, its options also when it is closed, and what was answered.

## Where each field comes from

| field | in the Keeper | on the page |
| --- | --- | --- |
| time of an answer | event `answered` | the service's history |
| who recorded it | actor of that event | the service's history |
| option id of an answer | only in the rows the page itself saved; events, decisions and items have none | the saved answer |
| end time of a cancelled item | event `cancelled` | the service's history |
| options of a closed item | the item keeps `choices` | the page's data file |
| when it was asked | event `item_created`, on the item as `created_at` | the page's data file |

The data file is rendered by a program in Python, so what it does not have goes through the service:

- H1 `GET history` below `/next/api/`, for the owner's login only, answers `items`: by item key the latest `answered` and `cancelled` event, each as `at` and `by`, under the key in effect.
- H2 `GET history` carries no option id and no options: the id comes from the saved answer in `GET state`, the options from the data file.
- H3 the service keeps in memory the latest end of each item. A first reading that fails is an error, not "still loading". A thread of its own reads the Keeper's `changelog`, whole the first time and then only after the last event read, so only what is new is sent; the Keeper still scans every event for each reading. The whole service starts at most one reading in 30 seconds, whoever asks; a request in between gets what is held, with `read_at`, the time of its reading. A reading holds up no `GET state`, save or look-up of old names inside the service; the old names are asked for before it starts. A request waits at most a second for it. Until the first reading is done the reply says `loading`, and the page says "Older entries are still loading." and asks again. Where the reply cannot be had, or says `failed: true` because the last reading did not succeed, the page says "Older entries could not be read now." and asks again after 30 seconds. One missing reply (404) is asked for again after the same pause; a second one in a row ends "still loading" and counts as a reply that cannot be had; a page whose service never answered asks twice and says "Older entries are not switched on yet." Entries whose `read_at` is more than two minutes old, or that are held from before a reading that failed, are shown with "Older entries as of <time>."
- H4 `changelog` has no page size. The service reads each answer of it entry by entry, up to 64 MiB, the limit of its keeper client, holding none of the list, and calls again after the last whole entry until it has the end; a reading that fails keeps what it has read and the next one goes on from there. The Keeper's paged `events` verb cannot serve here: it shows a principal only the events addressed to it, which for the service is none of these. So while the Keeper builds a reply, a save waits for it: paging needs a change of the Keeper or of the service's role. With 100,000 events of an empty payload a reading held the Keeper's lock for 0.5 to 0.65 s, whole or incremental.
- H5 without the service, or while it cannot read and holds nothing, the page shows the times of its data file.

## Tests

- T1 `ui/src/model/history.test.ts`: what is listed, the order, each form of answer and time, filters and search, 600 entries.
- T2 `ui/tests/history.spec.ts`: rows, filters, search, portions, the way into a row and back, at three widths.
