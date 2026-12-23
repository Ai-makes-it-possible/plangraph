# WEB-QUESTIONS-HISTORY (the page part)

- plan_source: keeper item `plangraph:WEB-QUESTIONS-HISTORY`; fields that the plan does not hold are the service batch
- decision: the owner, 2026-12-23: "Ensure the questions and task history will also be viewable to see the past"

## Rules

- E1 the page Questions has the parts "Open" and "History" (`#/questions/history`).
- E2 History lists, newest first: every item with the mark `operator` or of kind `question` or `operator_task` that is done or cancelled; every item with an `answer` that no longer waits for the owner; and every answer saved on the page, also of a key that the plan does not hold. A rule is never listed, whatever of this holds for it; the page Questions does not list it under "Answered" either.
- E3 a row has the title, the project in its colour, whether it is a task or a question, the options as the plan has them, what was answered, when, and the state of the item; "Done" and its day are said once.
- E4 an answer saved on the page is the answer. `answer.text` of the item, with its decision number, is shown beside it only when it says something else (aside: spaces, letter case, the sign at the end of a sentence, and one matching pair of quotation marks around the whole answer; an answer that a shell or a program may read, that is a listed program, a PowerShell verb, an option, backticks or one of the signs `" $ \ / | = < >`, is compared sign for sign), as "The plan holds: …"; without a saved answer it is "Answer: …". The `note` of the item is named as a note, and left out where it says the saved answer again. The same in a row and in the opened entry. With none of them the row says "The plan does not hold what was answered."
- E5 when is the time of the saved answer, else `done_at`, named "Done", else `updated_at`, named "Last changed".
- E6 filters by project and by time (all, 7, 30 and 90 days) and a search over title, key, answer and note. Rows are shown 50 at a time with "Show more".
- E7 a row opens the page of the item, which shows the question as the plan holds it now, its options also when it is closed, and what was answered.

## Tests

- T1 `ui/src/model/history.test.ts`: what is listed, the order, each form of answer and time, filters and search, 600 entries.
- T2 `ui/tests/history.spec.ts`: rows, filters, search, portions, the way into a row and back, at three widths.
