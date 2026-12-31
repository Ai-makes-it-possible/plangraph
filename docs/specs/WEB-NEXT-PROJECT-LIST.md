# WEB-NEXT-PROJECT-LIST

- plan_source. Batch brief UI-4, item WEB-NEXT-PROJECT-LIST. SHA-256 of the item key a94eb38ad97978f99a5f08a5a48e4ff32fc39243f823b200bac4a6d7e22d1bf6
- base commit. 609ef56147f8d40f5aa6a9227dbe7be6ef61531f
- card SHA-256. 42d93bbeb6503689828259e109e4adfde8970ca7bad3020ab07118cdb804f325
- tree SHA-256. aa2e0a34888190aae5d08d9ab64ba95df9b269a673a86e56812ebef70e84ab5e
- evidence_after_deploy. Open /next/ with the live groups.json and compare the first rows with its project order.

## Objective

The start page of `ui/` shows the projects, their work and their open wish counts. The title row shows the count of projects with work and the control for changing their order.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467), the item text of batch UI-4 and the owner’s 2026-12-27 instruction to put wishes in their projects.

## State and ownership

The reader's order is kept in browser storage under `plangraph-ui.project-order`. Start order and paused reasons come from `groups.json` (`projects[]`).
The Rust publisher reads the version 1 Keeper dispositions from the snapshot used to render the plan. It adds a scalar `deployment_status` to each done item and
`deployment_progress[project]` with `total` and `phases[track]` counts, using `no phase` for an item without a Keeper track.
Each count has `done` and its partition `merged` (Keeper `pending`), `deployed`, `nothing_to_deploy` and `unknown`. A missing or unreadable disposition counts as unknown. Published projects and tracks with no done items have zero totals.
Each reader's totals use only the items in their scoped plan. The reader gets the disposition without the underlying installation duties.

## Project wishes

The project panel reads the direct dependencies of `plangraph:OWNER-WISHES` in the published plan. A valid `Project: ID` line names the project. Otherwise the project comes from the wish key, and an unknown named project is flagged in its row. The open count beside a project links to its panel. Below the table, a disclosure totals open wishes for hidden projects and links to each project’s wishes. It reads “1 wish in hidden projects” for a single wish and is absent at zero. In the project title row, Wishes opens a 420 px panel over the graph or a full-width view on a phone. The graph and any covered phase or item panel are inert while wishes are open. The address records whether it is open. Escape first dismisses an open full-title popover in browsers that support it. Escape closes the active wishes, item or phase panel in browsers with or without popover support.

Each row links to the item and shows its recorded state and a count of done work among its direct predecessors. Only done work fills the bar, and work in progress is counted beside it. It says “no work items yet” when the count has no work. The details button reveals the quoted words with their dates, the visible result, the check and the state date. A missing or malformed field reads “not recorded”.

The project’s Wishes button uses the same open count as the Projects list. A project with only finished wishes still opens its panel from the button.

The parser reads these forms from the published fields.

- `description` has a line such as `His words: "Use paper" (01-03); "Make a flap" (12-31).` It accepts one or more dated quotes separated by commas, semicolons, slashes, whitespace or a space-delimited “and”. The final period is optional.
- `description` has a `He sees: …` line for the visible result and a `State YYYY-MM-DD: …` line for the recorded state. The newest valid state date wins. For entries with the same date, the last line wins.
- `done_criteria` starts with `Check: ` and ends with `Or: his word.` Whitespace separates the check from that closing phrase.

Open wishes sort by the earliest quoted date, with undated wishes last. Each quote uses the most recent calendar occurrence of its month and day on or before the state date, including the latest leap day for a February 29 quote. Closed wishes are under “Finished wishes”, initially folded. Cancelled wishes carry a “Cancelled” label alongside their recorded state and work count.

## Call paths

`ui/src/App.tsx::App` renders `ui/src/pages/ProjectList.tsx::ProjectList`, which reads `ui/src/model/projects.ts::projectRows` and `orderRows`.
`wishesByProject` in `ui/src/model/wishes.ts` groups the published wishes for both the Projects count and the ProjectPage panel. Wish progress uses the same count as projects.

## Reuse

The table and its phone cards from the comparison page; `ui/src/model/counts.ts::count` is the one counting rule, also for the graph.

## Tests

`ui/src/model/projects.test.ts`, `ui/src/data/groups.test.ts`, `ui/src/model/wishes.test.ts` and `ui/src/pages/WishList.test.tsx` (Vitest); `ui/tests/projects.spec.ts` (Playwright).

## Non-goals

The Keeper owns recorded deployment state. A project with missing deployment data shows “Not known”. A partial project with a known deployment shows how many are recorded and includes unknown items in its project summary.

## Acceptance

Counts equal a count over the data; a paused project shows its reason; finished projects are behind a closed switch; button, drag and keyboard move rows and the order survives a reload.

Written by the implementer together with the change; no separate design review ran.
