# Web interface

The main page of plangraph: `plangraph live-page publish` builds it into the folder the web server
serves (see `../deploy/README.md`). TypeScript, React 19, Vite, Tailwind 4 and shadcn/ui components.
It is a static page with its data files beside `index.html`, served at whatever path the folder is
served.

## Build

From a clean checkout (Node 22.18 or newer):

```sh
npm --prefix ui run from-clean
```

The result is `ui/dist/`. No package install script runs, and the built page asks no other server.

## Data

The page reads files that lie beside its `index.html`:

| File | Content | Without it |
| --- | --- | --- |
| `plan.json` | the published plan | the page says that there is no plan data |
| `groups.json` | groups of phases (short and long names), an optional plain `title` per phase, project names, order, hidden, finished and paused projects, phases shown as one box, items not sorted yet | every phase stands in "Not sorted yet" |
| `agents.json` | agents per host; optional `host_id`, `last_contact_at` and `resources` (used, allowed and total cores, memory, disk; used and allowed places) | the older `agents_view` of the plan is shown, with its age |
| `pull-requests.json` | open pull requests of one repository | the page says that there is no data |

Each file is read and checked by one module in `src/data/`; no other code touches raw JSON. A file is
absent only on 404 or when the start page comes back; a server fault, 20 s without an answer, a
redirect or a wrong form make it "could not be read"; so does a table given as `null`, while a
missing one is empty (`agents: null` of one host is said of that host alone). A broken entry is
skipped and counted.

## Saving under the owner's login

The order of the projects and the answers come from the service below `/next/api`
(`../docs/specs/PG-ANSWER-UI.md`); only `src/data/owner.ts` talks to it. The page reads the state at
the start, every 60 seconds and when the window gets the focus. Until an order is saved the list
shows the order of `groups.json`. With `can_write` the list has "Change order" and "Undo"; "Saved"
stands there only for what the service has confirmed. Without the service, or without the right to
write, the page shows one line that says why and no control, and keeps the last order it has read;
in an open edit "Save" is off until saving is possible again. After a reply that was lost, only the
service's own answer ends "Not confirmed yet". The browser keeps no order of its own.

## Questions

`#/questions` lists what is asked of the owner: the items that are the owner's (`waits_on_operator`, not done,
not cancelled) and have at least 2 options, those of hidden projects included. A decision record is
never asked. First stand those with a deadline that is not over, the earliest first; then they follow
the order of the projects, as the page Projects shows it, and inside a project the one that blocks the
most; `#/questions/<key>` shows one. Once the saved answers have been read, the menu counts those
without an answer. The owner's other items are folded as "Yours later", each with "Waits for …" or
"Not asked yet", and carry no red mark; their page offers no option, only the field for the owner's own words, with "later" and "tell me more" below it.
A rule (kind `decision`, id `RULE-…`) is in force: it is listed nowhere and nothing waits for it.

A question that lacks a reference, a line `Live:`, `choices.blocks`, a consequence or a recommendation
is asked all the same and says so in one line. The age of a check is shown, in the warning colour from
24 hours on. The option named by `Recommended:` is marked "recommended", the one in `choices.default`
"taken without an answer". The text of a waiting question stands open above the options. Lines that
number on by one, from any first number, show as a list with the numbers of the text.

Every item with a saved answer is listed under "Answered", whoever it belongs to now and whether it is
open, done or cancelled; a key the plan no longer holds is listed by the key. The details of such an
item link to its page as "your answer". A saved choice is shown in the words the service stored with
the answer, never by the present label; an answer without stored words is shown by its option ids.
"If you do not answer: …" stands whole in the list.

The page Questions lists what can be answered or done now: questions with options and tasks with a
guide that wait for nothing, filtered as "All", "Questions" or "Tasks" and by project. Tasks without a
guide stand in a closed group below. A task's text reads as a guide:
numbered steps, a copy button at every command, how long it takes and how one sees that it worked,
where the text says so (`src/model/guide.ts`). "History" (`#/questions/history`) lists what was
answered, done or cancelled, and says where the plan does not hold the answer. Every project has one
colour on every page, given by the age of its oldest item (`src/model/colours.ts`), always with its name.

An answer the service cannot read is said to be saved and unreadable, never replaced by an older one; so
is a saved order. Where the service leaves out whether an item changed, the page says it could not check
and takes the care of a changed one. A failed read of the state does not push aside what a read under
way with it brings; a 401 or 403 counts whenever it comes.
An answer carries a digest of the question it was given to. When the question has changed in the
keeper meanwhile, nothing is stored and the page shows the present one until `plan.json` has it.

What the plan's `choices` cannot say stands at the end of the description, read only by
`src/model/decisionParts.ts`. The block ends at the first blank line, and with a second heading
none of its lines counts:

```
Decision parts:
Ref: <item:KEY | decision:D-n | pr:n | pr:NAME#n | doc:PATH | doc:NAME:PATH>
Recommended: <option id>
No default: <what happens or waits without an answer>
Several answers: yes
Live: no
Live: read <RFC 3339 time> <source>
```

A doubled, unknown or broken line counts as missing. `choices.refs` and `choices.multiple` win when
the file has them. A `pr:` or `doc:` reference becomes a link only when `plan.json` names the
repository in `repositories` (`{"<name>": "<owner>/<repository>"}`; without a name in the reference,
the name is the project's); otherwise it stays text.

Each tab keeps only what is not confirmed yet: per login and item the chosen options, the text and,
once "Save answer" was pressed, the whole request, which is sent again unchanged after a reload.
While the service of a known owner does not answer, "Copy answer" takes it along.

`src/data/viewer.ts` alone knows who is logged in. Everything read, typed, sent or retried belongs
to the number of one viewer, and a change of login or right to write, or a 401 or 403, ends it.

## A project

A project opens with its groups closed; a group opens to its phases and a phase to its items. Every
group, phase and project has a bar and the counts "done", "in work", "waiting" (for another item or
the owner) and "missing" (open and ready), which add up to its items that are not cancelled
(`src/model/counts.ts`). The finished phases of a group are one box, "N finished phases", that opens;
a finished group stands last and grey. What no group holds is one line, "Not sorted yet: N", that
opens the list. The rules are in `../docs/specs/WEB-NEXT-GRAPH.md`.

Addresses are in the hash, so no server rule is needed: `#/`, `#/now`, `#/pulls`, `#/questions`,
`#/project/<name>?open=<groups>&done=<groups>&phase=<phase>&item=<id>&view=graph` and `#sel=<item key>`.
The groups stand in the order they were opened, `done` names those whose finished phases are shown, and
`open=other` or an empty `phase=` is the list of what is not sorted yet.

Links of the old page still work: `#sel=<item key>`, `?sel=<item key>` and its other `#` fields open
the item, else the project they name, else the page of the old tab, and the address takes its new
form without a history entry.

Select the last breadcrumb to read its full text when the path shortens it.

## Now

Provider, Project, Type and All each count every reported agent once on readable hosts. Old and
silent entries take precedence. Explicitly unknown activity has its own count, separate from
unknown agent roles. A confirmed wait for a free place counts as waiting even when process
liveness is unknown. An agent reported as waiting counts as a wait even when its reason is
missing. Older records can still indicate a wait by its reason alone. An agent row shows its age,
including time spent waiting. The hand mark identifies linked work awaiting the owner.

## Telemetry

Project, computer and model filters saved in a telemetry address remain visible if their source
becomes unavailable. Choose **All** to clear a filter from the address. Short resource ranges
use the five-minute history when it covers the selection. The export names the resolution and
keeps the recorded units. Cards without plots come first in each section. Plot axes end at the
publication time or the selected end, whichever comes first. The chart displays merge times in
hours and disks with known capacity as percentages. Compact storage readings on Now and Telemetry
choose GB or TB for each amount and show up to three significant digits.

## Tests

```sh
npm --prefix ui run typecheck
npm --prefix ui test              # unit tests (Vitest)
npm --prefix ui run build
npm --prefix ui run test:browser  # browser tests (Playwright) against the build
```

`UI_BROWSER` names the Chromium executable for the browser tests; without it Playwright uses its
own download (`npx playwright install chromium`). Where a display is set and the headless browser
then paints no frames (seen under WSL), run them with `DISPLAY` and `WAYLAND_DISPLAY` unset. The tests serve `dist/` below a folder, use
invented data and fail on any console error or request to another server.
