# WEB-NEXT-DETAILS

- plan_source. Batch brief UI-4, item WEB-NEXT-DETAILS. SHA-256 of the item key b72fe32be3f6f60c382bcce74515cf25b967dff6b4f15cd3c4f3c78f7d86f02f
- base commit. 34ba4f190a18acf04dbecdfc074fb74b5d76c85d
- card SHA-256. 3fe459e2867982f03bf48b8306d9a6508b7e3052a1be39599c5422dc8fe1f25b
- tree SHA-256. 0ce9c8a0cae68fc4cb422a2022c570ad988a0017b522289ccebe606545e3c41e
- evidence_after_deploy. Open an old `#sel=` address of the live plan.

## Objective

Every item of the plan has an address and shows its details in the side panel, readable on a phone.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467) and the item text of batch UI-4.

## State and ownership

The address owns the item (`item=` in a project address, or the old `#sel=<key>`, which is replaced by the project address once the plan is loaded). No state is stored.

## Call paths

`ui/src/App.tsx::App` resolves `#sel=`; `ui/src/pages/ProjectPage.tsx::ProjectPage` hands `ui/src/pages/ItemDetails.tsx::ItemDetails` to the phase panel, or shows it alone for an item without a phase; `ui/src/model/details.ts` builds waits, dependents and evidence rows.

## Reuse

The phase panel, `ui/src/model/jump.ts::jumpTo` for every item link, `ui/src/graph/states.ts::STATE` for the state words.

## Tests

`ui/src/model/details.test.ts` and `ui/src/data/pulls.test.ts` (Vitest), `ui/tests/details.spec.ts` (Playwright, three sizes).

## Non-goals

Editing items; rendering markup in descriptions; asking another server for names or states.

## Acceptance

State, waits, description, done criteria, priority, dates, dependencies both ways with state (a cancelled one stands among them as cancelled and is not waited for), evidence and reviews are shown without object dumps and without sideways overflow at 390 px; a link to a commit or pull request only with a known repository; an unknown key is named; Escape steps from item to list to graph.

Written by the implementer together with the change; no separate design review ran.
