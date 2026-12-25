# WEB-NEXT-SHELL

- plan_source. Batch brief UI-4, item WEB-NEXT-SHELL. SHA-256 of the item key 9e175f728cf802cdb08f807556d255933dc9d4937f26f981eaa2db7086ea8b42
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. 1147b73dba1fd8c08884711c01aff5de951d70ed65b5573968cc17f63d00da2a
- tree SHA-256. 949e55f2023027561704d6880a75b0dbe602f73b0545d249881ea9d5d8cc5468
- evidence_after_deploy. Open /next/ and read the build stamp and the data age.

## Objective

Add `ui/`, the static React frame of the new plan interface at /next/.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467) and the item text of batch UI-4.

## State and ownership

The page holds no server state. `ui/src/data/` owns the reading of each file beside the page; `ui/src/lib/route.ts::parseHash` owns the address.

## Call paths

`ui/src/main.tsx` renders `App`; `ui/src/data/useData.ts::useData` loads the files through `ui/src/data/load.ts::loadFile`; `ui/src/shell/Shell.tsx::Shell` frames every page. `App` loads the script of a page when the page is first opened (`ui/src/shell/lazyPage.tsx`), The graph library, the layout and its worker are fetched only once a graph is asked for: the groups of a project drawn as boxes, or a phase shown as a graph. A project that shows its groups as a list, as it does on a phone until the graph is asked for, and a project without groups load none of them. Where an address opens the graph of a phase over the groups, the groups are fetched and laid out once that graph is closed. While a script is on its way the frame stands and says "Loading the page…"; one that cannot be had is said, with "Load again". `ui/tests/graph.spec.ts` "UI-FLOW-SCALE" holds the compressed scripts that are loaded for each page, the layout worker included, under 700 kB, and those of all pages together under 1 MB. It also names, for each visit, exactly the scripts it may ask for, so that a script fetched without use fails whatever its size. The limit per page is what a reader pays: a browser fetches no script of a part that is not open, so the sum may grow while no page gets heavier, and one page over 700 kB fails by itself however small the sum is.

## Reuse

Build settings and shadcn/ui components are taken from the comparison page the owner accepted. The old page under `src/plangraph/web/` stays untouched.

## Tests

`ui/src/lib/route.test.ts`, `ui/src/data/data.test.ts`, `ui/src/lib/format.test.ts` (Vitest); `ui/tests/shell.spec.ts` (Playwright, three sizes). All fail on the base, where `ui/` does not exist.

## Non-goals

Serving the folder (WEB-SERVE-FOLDER); CI wiring.

## Acceptance

`npm --prefix ui run from-clean` builds from a clean checkout; type check, unit and browser tests pass; no console error, outside request or sideways overflow at 1440x900, 1024x768 and 390x844.

Written by the implementer together with the change; no separate design review ran.
