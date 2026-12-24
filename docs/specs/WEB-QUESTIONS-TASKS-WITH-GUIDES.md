# WEB-QUESTIONS-TASKS-WITH-GUIDES (the page part)

- plan_source: keeper item `plangraph:WEB-QUESTIONS-TASKS-WITH-GUIDES`; the rule in the keeper that asks for a guide is a later batch
- decision: the owner, 2026-12-23: "Ensure that also Tasks to do with guides will be added to the Questions page"
- decision: the owner, 2026-12-23, after the pictures: a task without a guide does not stand between what can be done now, and each "It worked when …" stands at its step

## Rules

- E1 a task is an item with `wait: task` or of kind `operator_task`. Every other item of the list is a question.
- E2 a task is ready when it is the owner's, `open` or `claimed`, and no item it depends on is in the plan, unfinished and no rule. A ready task waits for the owner, with or without options: `waitsForOwner` in `ui/src/model/counts.ts` stays the one function that the menu number, the map, the details panel, the page Now, the list and the form ask. A task that is not ready stays under "Yours later" with its reason ("Waits for …", "In review"), unless it has options, as before.
- E3 the page Questions has one list of questions and tasks with a guide, with the filters "All", "Questions" and "Tasks", each with its number; the numbers of the project filters count the same entries. The number in the menu is the length of the whole list, whatever filter is set. The line at the top says it in words and, behind it, how many more tasks have no guide yet.
- E4 the text of a task is read as a guide (`ui/src/model/guide.ts`): lines that begin "<number>. " or "<number>) " are numbered steps, also with commands and blank lines between them; a number that does not follow on starts a new list.
- E5 a fenced block is one command with one button, copied exactly as it stands, with its leading spaces and line breaks. Where lines of it begin with "$ ", each such line, with the lines it continues on, is a command of its own, and the other lines are output, shown and not copied. Outside a fenced block a command is: a line that begins "$ ", with the lines it continues on; the first line that is not empty after a line that ends with ":" and says to paste, type, enter or run it, whatever that line ends with, unless it is a numbered step; or a span between backticks that holds a space and begins with the name of a program, a PowerShell verb or has an option. A line is continued when it ends with an odd number of backslashes; an even number is escaped backslashes. Line breaks are given as LF, also when the text came with CRLF: that is what a shell expects. Each command has its own button "Copy", which puts exactly the command on the clipboard and then says "Copied". Without a clipboard the page says to select the text and copy it. Commands and all other text are text, never markup.
- E6 a sentence "It worked when …" or "You see that it worked when …" stands at its step, once. Above the steps a box says how long the task takes, where a sentence before the first list says "It takes …" or "together about …", and how one sees that the whole task worked: a whole sentence outside the steps of a text with at most one list, which is then not said again below, as a sentence "It takes …" before the first list with nothing but the time is not. A time in a step or behind a list stays where it stands and the box does not say it. With several lists a sentence about how it worked may be about one part and stays where it stands. A box with nothing in it is not shown.
- E7 a task without numbered steps has no guide. One that waits for the owner stands in the closed group "Tasks without a guide yet (N)" below the list and above "Yours later", with the same row; the filters act on the group too. Its row and its page say "No guide yet; the session that asked has to write it", and words can be saved on it like on any other.

## Tests

- T1 `ui/src/model/guide.test.ts`: steps with commands between them, two lists, each form of command and what is none, how long, how one sees it, a text without steps.
- T2 `ui/src/model/waits.test.ts`: a ready task counts; one that waits for another item, one in review and a question without options do not.
- T3 `ui/tests/tasks.spec.ts`: the filters with their numbers, the menu number, the copy buttons, the group of tasks without a guide, the box, keyboard and phone.
- T4 `ui/src/model/questions.test.ts`: which tasks stand apart from what waits.
