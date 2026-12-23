# WEB-NEXT-QUESTIONS

- plan_source: keeper item `plangraph:WEB-NEXT-QUESTIONS`, read 2026-12-22 12.47 UTC
- changed by keeper item `plangraph:WEB-QUESTIONS-STAY-ANSWERABLE` (E2, E4, E5, E11 to E14, T1, T4, T5): a question that was ready once stays answerable, and the page says nothing false about what happens without an answer.
- base commit: 89a16b692
- card SHA-256: 5af1156675fca0521139fe77b94e91dff6c4e2514b53423e5714af3c73e57cfc
- tree SHA-256: 6e10abb79b3f3b1e81a62db41b2a0d90d066decde9f94a55e34d1675e789dfd2
- evidence_after_deploy: a screenshot of the page with its count next to the count over the same plan file, and one real answer with its keeper message number.

## Objective

A page "Questions" of the new interface shows what waits for the owner, the most blocking question first. He answers with one press or in his own words and sees that the answer is stored.

## Decision sources

D-7464 (new interface in React), D-7480 (saving through his login). The write path is `PG-ANSWER-UI`.

## State and ownership

- A question is an item of the plan file with `waits_on_operator` true, a state other than `done` and `cancelled`, and a kind other than `decision`. In the plan file of 2026-12-22 these are 89 lanes, 56 operator tasks and 39 questions; 109 decision records are not listed, because they wait for nobody.
- `choices` (options with id, label and consequence, default, deadline, blocks, and later refs) comes from the plan file as `src/plangraph/keeper/item_fields.py::parse_choices` stores it.
- Answers come from `GET /next/api/state`, never from the browser's storage. Only what is not confirmed yet is kept, in the tab's own storage (`sessionStorage`), so that it lasts over a reload and no two tabs share it, per item: chosen options, text, and once "Save" was pressed the whole request with its `request_id`. It is deleted after `saved: true`. After a reload an unconfirmed request is repeated unchanged.
- The time of a reading from the running system (the line `Live: read <time> <source>` of a description) may be up to two minutes in the future, because clocks differ.
- `ui/src/data/owner.ts` comes from `PG-PROJECT-PRIORITY`, which is built first. This item does not change it.

## Call paths

- E1 `ui/src/data/plan.ts` reads `choices` and `wait` with safe defaults. A choice that cannot be read counts as none.
- E2 `ui/src/model/questions.ts::questions` gives the list. What a question blocks: all items that are not done and depend on it, directly or through others; gates and goals are followed but not counted; done and cancelled items are neither counted nor followed; every item counts once, and never the question itself, also in a circle. Order: first the questions whose deadline is today or one of the next 7 days (UTC), the nearest deadline first. All others, a deadline that has passed included, and those with the same deadline, go by the number of blocked items, then their highest priority, then the older question first, then the key.
- E3 address `#/questions` for the list, `#/questions/<key>` for one question. The main menu shows "Questions" with the number that are still without an answer. The mark for waiting items on the other pages links here.
- E4 one question shows: the title as the sentence to decide; project; age in days; deadline, marked when it is over; the check of E13; what it holds up (E14); the options; the free text; the references; the full description folded away.
- E5 options are radio buttons, or check boxes when the item allows several (`choices.multiple` true). Each shows its label and what it leads to. "Recommended" and "what happens without an answer" are two fields: the option that the line `Recommended: <option id>` of the block `Decision parts:` names is marked "recommended", and the option of `choices.default` is marked "taken without an answer". Both marks may stand on one option. Without such a line, or when it names no option, nothing is marked recommended. No option is selected in advance. The digits 1 to 9 choose an option while the focus is not in a text field. An operator task without options offers "Done". Only items in `open`, `claimed` or `in_review` can be answered, the same rule as in the service; any other state is shown without a form. Free text is always there; without options the page says "No options were given. Answer in your own words."
- E6 references: `choices.refs` when present, else what the text names. Items open in the details panel, pull requests at GitHub, decisions as their text from the plan file (`decision_text`), or only their number with "text not in this file" when it is missing there. Only the forms `item:`, `decision:`, `doc:` and `pr:` and, in plain text, item keys, `D-<n>` and `#<n>` become links. The address is always built from a fixed table of repositories in the plan data; a name that is not in the table, and every other form, stays plain text.
- E7 "Save answer" uses `ui/src/data/owner.ts::saveAnswer`. States: not answered; saving; "Saved, <name>, <time>", only for `saved: true`; "Not saved: <reason>" with everything kept and a button to try again; "Not confirmed yet" while the outcome is unknown, with up to 3 repeats of the identical request. A changed answer gets a new `request_id`. After "Saved" the page shows "Taken by <to>" once `delivery` is `confirmed`, before that "Not read by <to> yet"; it reads the state again every 60 seconds and when the window gets the focus. The item leaves the open part of the list when it has an answer and stands under "Answered, not closed yet" until its state changes.
- E8 on 409 the page shows the newer answer with name and time and asks whether to replace it. A yes is a new request with a new `request_id` and the number that is shown. With `item_changed` the page says that the question changed after the answer and offers to answer again.
- E9 choosing and typing are possible only while a login that may write is known. Else the form is closed and one line says why: "Only the owner can save answers", "Saving is not reachable now", or, before the first read, "Waiting for the service to say who is logged in." When the service stops answering a known owner, the form stays open without a save button, and "Copy answer" puts key, options and text on the clipboard. A state for another login or without `can_write`, and a 401 or 403 of any request, end what was read at once: answers, order and open edit are dropped, no retry is sent, and the drafts stay in the tab until their login is back.

- E10 an answer is given to the question that was on the page. `POST /next/api/answer` carries `shown`: the lower-case hex SHA-256 of the UTF-8 text of these parts joined by U+001F: title, description, `choices.default`, then for each option in the file's order its id, label, consequence. The raw values of `plan.json` are used and a missing one is the empty text; without choices the list ends after the default. When the item differs, the service stores nothing and answers 409 `{saved: false, changed: true, question: {title, description, choices}}` with the present raw values. The page then shows this question with "The question has changed. Please read it again.", and shows it until the plan file carries the same text. The typed text stays and every chosen option is taken back; when the description differs, "Full description" stands open, and where no text of it is left it says "The description was removed." The sentence and the open description last, also over a reload, until the next save is confirmed or the draft is dropped; a later change may add to them and never takes them away, and a text it brings stands open in place of the sentence. The next save has a new `request_id` and the new `shown`. Shared example, a unit test of the page and of the service: title `Which colour?`, description `Two signs.`, line feed, `Ä`, default `blue`, options (`blue`, `Blue`, `Reads well`) and (`green`, `Green`, no consequence) give `c70c882c7d7f8d417f0973b40afd25cd20df3357e258d059acc35c87eedd75be`.

- E11 every question without an answer says above the options what happens then, and shorter in its row of the list. It speaks of `choices.default` and `No default:` only, never of the recommendation. With a default and a deadline: "Without your answer by <day>: <label of the default>." and "If you do not answer by <day>: <label>". Without a deadline: "Without your answer: <label>." and "If you do not answer: <label>". Once a read of the saved answers has succeeded that began at least two minutes after the end of the deadline day (UTC) by the computer's clock, the allowance for clocks that differ: "No answer came by <day>, so this was taken: <label>. You can still change it." and "Taken after <day>: <label>". Without a default, with the line `No default: <text>`: "Without your answer: <text>" above the options and "If you do not answer: <text, cut as in E14>" in the row. With neither, nothing is said. The page shows <text> as it is written and adds no verb, because it cannot know whether the text says what happens or what is held up. So the line is written to read after "Without your answer: ": "on Friday the old fence is taken down" says what happens; "the start of the plan, because the order of the builds is not set", the older form, names what is held up.

- E12 a question is ready, and counted, when it has: 2 to 4 options with a consequence each; a recommendation or a default, that is a line `Recommended:` or `choices.default` or a line `No default:`; `choices.blocks`; a reference; and a line `Live:` that can be read. A `Recommended:` line that names no option is missing as "the recommendation names no option". An item with a default and no `Recommended:` line stays ready as before. The age of a check never takes a question out of the list. A time of reading more than two minutes ahead is a broken `Live:` line. A doubled line counts as no line.
- E13 the row and the question say when the state was last checked: "Checked <age> ago: <source>", where the age is "just now" (without "ago") under one minute, else whole minutes, hours, or from 24 hours on days; from 24 hours on the words have the warning colour. `Live: no` gives "Not checked in the running system."
- E14 the number of items that wait is said only when there is one or more: "Blocks N items", in the question with the three most important as links, followed by "It holds up: <choices.blocks>". When none waits, the row says "It holds up: <choices.blocks, cut>" and the question the whole sentence. A cut keeps the whole words within the first 100 characters and ends in "…"; a single longer word is cut at 100.

## Reuse

The frame, the details panel, the search and the notes of the React interface (`ui/src/shell`, `ui/src/pages/ItemDetails.tsx`, `ui/src/model/details.ts`). The old page's form (`src/plangraph/web/page_qa.js`) is a source for texts only; its browser store is the fault this item removes.

## Tests

- T1 `ui/src/model/questions.test.ts`: which items are listed, blocked items through gates and in a circle with the exact number, cancelled items, the order with ties and with near deadlines, answered and closed items, broken choices, what a question lacks (E12), the check (E13) and the cut (E14).
- T2 `ui/tests/questions.spec.ts` against a stub of the write paths, with invented projects: answer by pointer, by keyboard only and at 390x844; several options; free text; task "Done"; "Saved" only after the answer; "Not saved" keeps options, text and request also after a reload; unknown outcome; conflict; the change from "Not read" to "Taken" without a reload; item in another state has no form; reference forms that are broken or point to a foreign address stay text; no login that may write; path missing; the text of an item is shown as text and never as markup.
- T3 the number in the menu equals the number of the list.
- T4 one table test of the marks of E5: default and `Recommended:` line absent, alone, equal, different, naming no option, doubled.
- T5 four invented questions with a default, no default with a day, an old check, `Live: no` and a recommendation that differs from the default: `ui/tests/stays.spec.ts`.

## Non-goals

The form that agents must fill in (`QUESTION-HAS-OPTIONS-AND-REFERENCES`), many answers in one step (`UI-INBOX-BATCH`), messages to a phone (`Q-API-PUSH`), card questions of running workers (`QUESTION-ONE-CONTRACT`).

## Acceptance

T1 to T3 pass with `npm test` and `npm run test:browser` in `ui/`. The pictures of desktop light, desktop dark and phone go to the owner before the merge.

## Review r1

GPT 6.2 high, 2026-12-22, 7 points, all taken in. States: the plan file knows only `open`, `claimed`, `in_review`, `done` and `cancelled` for items (`ui/src/data/plan.ts::STATES`); the rule in E5 also holds for a state that comes later.
