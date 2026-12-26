# WEB-NEXT-GRAPH

- plan_source. Batch brief UI-4, item WEB-NEXT-GRAPH. SHA-256 of the item key ec50d54e34370ff3a515c8df789098667cbb60c3609d0661a49f7315113f8e0d
- base commit. dce7ad647d9d1bf8e2eb89179be12bfa79f89e5e
- card SHA-256. fd8b9673c85af700a14ee24374a97c820e0e42fb592ea043555c1f9fdfe291fc
- tree SHA-256. 5983a83d607d09f5ec1ddc560ffc305f36bf764cf584ccabf064229607b4fbee
- evidence_after_deploy. Open the largest project of the live plan and open one group, one phase and one search result.

## Objective

A project of `ui/` opens as logical groups that expand into phases and items, fast and readable on desktop and phone.

The reader sees at once what was done and what is still missing, by group and not item by item.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467) and the item text of batch UI-4.

The owner's words of 23 December, on the grouping (ITEMS-STAND-IN-LOGICAL-GROUPS, part 2): all projects show their items in logical groups, so that done and missing are seen fast.

## Groups and counts

- G1 `ui/src/model/counts.ts::count` puts every item that is not cancelled into one of four: **done**; **in work** (claimed or in review); **waiting** (open, and it depends on an unfinished item or is the owner's); **missing** (every other open item). The four add up to all items, for a phase, a group and the project. The details of an item that counts as the owner's waiting say that it waits for the owner, also where nothing is asked yet. A key that stands in two rows of the plan is one item, the later row.
- G2 every group, every phase and the project show a bar with these four parts, missing as its empty rest, and the four counts with their words. The project's four counts are its legend. A screen reader hears the four counts of every bar and of the head of a group. A project without an item that is not cancelled shows none.
- G3 a project opens with its groups closed. A group opens to its phases, a phase to its items.
- G4 the finished phases of an open group are one box, or on the phone one row, "N finished phases", that opens. A phase is finished when all its items are done. A phase that the address names opens it. Tab goes through an open group as one sees it: the unfinished phases, that box, then what it opens. What is seen open, groups and finished phases alike, stands in the address, also where only the named phase opened it, so a search result or a link inside the project leaves it open. When the reader's own click opens finished phases, the view moves to them: up as far as they fit while their box stays in sight, sideways to the whole row or, of a wider one, its start. An address or Back opens them without that move. A new picture moves the view only for the latest wish, the item chosen, the group opened or the finished phases opened by a click, and as soon as it holds it; without a wish what is seen stays, and where nothing would be left in view all of the picture is shown. A movement by the reader ends the wish: a drag, the wheel, a pinch, Fit, a focus that moves the view, or Back. What writes an address, the path line too, keeps only groups that have phases in the project.
- G5 a group whose phases are all finished stands after the others and is grey. The order of `groups.json` holds otherwise, and each group keeps its colour.
- G6 items that no group holds are not drawn as a group. One line, "Not sorted yet: N", among the buttons of the project, opens them as one list; there is no line when N is 0. An address of such an item or phase opens that list.
- G7 a phase without a title in `groups.json` shows the title of the item of its name. An entry for an item or a phase that the plan does not hold changes nothing.

## State and ownership

The address owns project, open groups, opened finished phases, phase, item and graph switch (`ui/src/lib/route.ts`). `groups.json` owns groups, phases, names, merged phases (`same_as`) and unsorted items; the page holds no list of them. A phase it does not name is counted and listed under "Not sorted yet". A phase entry with `same_as` and a group gives that group to the phase it names, where that one has none of its own, also when no item stands in the phase of the entry. The switch for all links is kept in the browser. Laid out scenes are kept in memory.
The viewport places each opened or closed group layout before the next paint. An opened group that fits stays whole when the view leaves room for its neighbours. The graph clips overflow so native scrolling cannot move a box away from its panned position. On the phone the group count and deployment summary share a header row when space allows.

## Call paths

`ui/src/pages/ProjectPage.tsx::ProjectPage` builds `ui/src/model/tree.ts::buildTree`, composes `ui/src/model/scene.ts::composeScene` and draws it with `ui/src/graph/Canvas.tsx::Canvas`; `ui/src/graph/PhasePanel.tsx::PhasePanel` lists items or draws `ui/src/graph/ItemGraph.tsx::ItemGraph`; `ui/src/model/engine.ts::workerEngine` runs elkjs in a worker.

## Reuse

The layered layout with its grid of unlinked boxes, the flow canvas and the item card come from the comparison page. One counting rule, `ui/src/model/counts.ts::count`.

## Tests

`ui/src/model/graph.test.ts` (Vitest) and `ui/tests/graph.spec.ts` (Playwright, three sizes) cover layout, navigation, filters and scale. The browser test compares the group's button in its first rendered frame and at rest on opening and closing. G1 to G7 also run through the sorted tests with 14 groups, 100 phases and 3,000 items.
The G4 latest-wish drag case in `ui/tests/drag.spec.ts` samples the clipped group button from drag release to click, including a native scroll request, and verifies that the click opens the group.
The pinned-name drag case in `ui/tests/review.spec.ts` pans until the phase is visible. If the panel fails to open, it logs and attaches the pointer-down, pointer-up and click targets from window and document capture, including the hit-test target and address.

## Non-goals

Editing the plan; arrows to other projects in the graph (the item details show them).

## Acceptance

First view shows groups only and no arrow until a box is pointed at, focused or the switch is on, then one per direction; no arrow runs over another box; an item waits for the owner only when unfinished and no decision; after a click the opened group is readable and a neighbour shows; groups open in place and close by name, Close all and Escape; at most 150 items drawn with the hidden count; search jumps; G1 to G7, by keyboard, at 390 px, in light and dark; no overlap; the scripts a page loads at most 700 kB compressed and all scripts together at most 1 MB; with a failing worker a reason and a plain list.

Written by the implementer together with the change; no separate design review ran.
