# WEB-QUESTIONS-TASKS-WITH-GUIDES (the page part)

- plan_source: keeper item `plangraph:WEB-QUESTIONS-TASKS-WITH-GUIDES`; the rule in the keeper that asks for a guide is a later batch
- decision: the owner, 2026-12-23: "Ensure that also Tasks to do with guides will be added to the Questions page"
- decision: the owner, 2026-12-23, after the pictures: each "It worked when …" stands at its step

## Rules

- E1 a task is an item with `wait: task` or of kind `operator_task`. Every other item of the list is a question.
- E2 a task is ready when it is the owner's, `open` or `claimed`, and no item it depends on is in the plan, unfinished and no rule. A ready task waits for the owner, with or without options: `waitsForOwner` in `ui/src/model/counts.ts` stays the one function that the menu number, the map, the details panel, the page Now, the list and the form ask. A task that is not ready stays under "Yours later" with its reason ("Waits for …", "In review"), unless it has options, as before.
- E3 the page Questions has one list with the filters "All", "Questions" and "Tasks", each with its number. The number in the menu is the length of the whole list, whatever filter is set.
- E4 the text of a task is read as a guide (`ui/src/model/guide.ts`): lines that begin "<number>. " or "<number>) " are numbered steps, also with commands and blank lines between them; a number that does not follow on starts a new list.
- E5 a command is: a line of a fenced block; a line that begins "$ "; a line of its own after a line that ends with ":" and says to paste, type, enter or run it; or a span between backticks that holds a space and begins with the name of a program, a PowerShell verb or has an option. Each command has its own button "Copy", which puts exactly the command on the clipboard and then says "Copied". Without a clipboard the page says to select the text and copy it. Commands and all other text are text, never markup.
- E6 a sentence "It worked when …" or "You see that it worked when …" stands at its step, once. Above the steps a box says how long the task takes, where a sentence outside the steps says "It takes …" or "together about …", and how one sees that the whole task worked: a whole sentence outside the steps of a text with at most one list, which is then not said again below. With several lists such a sentence may be about one part and stays where it stands. A box with nothing in it is not shown.
- E7 a task without numbered steps says "No guide yet; the session that asked has to write it", in its row and on its page. Words can be saved on it like on any other.

## Tests

- T1 `ui/src/model/guide.test.ts`: steps with commands between them, two lists, each form of command and what is none, how long, how one sees it, a text without steps.
- T2 `ui/src/model/waits.test.ts`: a ready task counts; one that waits for another item, one in review and a question without options do not.
- T3 `ui/tests/tasks.spec.ts`: the filters with their numbers, the menu number, the copy buttons, the missing guide, keyboard and phone.
