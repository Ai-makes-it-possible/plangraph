# WEB-NEXT-PROJECT-LIST

- plan_source. Batch brief UI-4, item WEB-NEXT-PROJECT-LIST. SHA-256 of the item key a94eb38ad97978f99a5f08a5a48e4ff32fc39243f823b200bac4a6d7e22d1bf6
- base commit. 609ef56147f8d40f5aa6a9227dbe7be6ef61531f
- card SHA-256. 42d93bbeb6503689828259e109e4adfde8970ca7bad3020ab07118cdb804f325
- tree SHA-256. aa2e0a34888190aae5d08d9ab64ba95df9b269a673a86e56812ebef70e84ab5e
- evidence_after_deploy. Open /next/ with the live groups.json and compare the first rows with its project order.

## Objective

The start page of `ui/` lists the projects with their counts, in an order the reader can change.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467) and the item text of batch UI-4.

## State and ownership

The reader's order is kept in browser storage under `plangraph-ui.project-order`. Start order and paused reasons come from `groups.json` (`projects[]`).
The Rust publisher reads the version 1 Keeper dispositions from the snapshot used to render the plan. It adds a scalar `deployment_status` to each done item and
`deployment_progress[project]` with `total` and `phases[track]` counts, using `no phase` for an item without a Keeper track.
Each count has `done` and its partition `merged` (Keeper `pending`), `deployed`, `nothing_to_deploy` and `unknown`. A missing or unreadable disposition counts as unknown. Published projects and tracks with no done items have zero totals.
Each reader's totals use only the items in their scoped plan. The reader gets the disposition without the underlying installation duties.

## Call paths

`ui/src/App.tsx::App` renders `ui/src/pages/ProjectList.tsx::ProjectList`, which reads `ui/src/model/projects.ts::projectRows` and `orderRows`.

## Reuse

The table and its phone cards from the comparison page; `ui/src/model/counts.ts::count` is the one counting rule, also for the graph.

## Tests

`ui/src/model/projects.test.ts`, `ui/src/data/groups.test.ts` (Vitest); `ui/tests/projects.spec.ts` (Playwright).

## Non-goals

The Keeper owns recorded deployment state. A project with missing deployment data shows “Not known”. A partial project with a known deployment shows how many are recorded and includes unknown items in its project summary.

## Acceptance

Counts equal a count over the data; a paused project shows its reason; finished projects are behind a closed switch; button, drag and keyboard move rows and the order survives a reload.

Written by the implementer together with the change; no separate design review ran.
