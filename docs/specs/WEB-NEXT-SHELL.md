# WEB-NEXT-SHELL

- plan_source. Batch brief UI-4, item WEB-NEXT-SHELL. SHA-256 of the item key 9e175f728cf802cdb08f807556d255933dc9d4937f26f981eaa2db7086ea8b42
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. ae6a80ea9f5e9542f2bc895508606b4bfdc85ada0ab7082ecbab022b0b65b72b
- tree SHA-256. 89f9db311fcffb58c20f15707820ad8a304495cca7c5824fbb6610a9fc8f0158
- evidence_after_deploy. Open /next/ and read the build stamp and the data age.

## Objective

Add `ui/`, the static React frame of the new plan interface at /next/.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467) and the item text of batch UI-4.

## State and ownership

The page holds no server state. `ui/src/data/` reads files beside the page and `ui/src/lib/route.ts::parseHash` owns the address. The page menu includes [Decisions](../ui/VIEWS.md#7-decisions), with a shareable address for each decision and for the applied filters. The menu links have hover titles where they appear as icons.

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

## Keeper read freshness

### Objective
Use the last confirmed Keeper read to judge plan freshness and name the snapshot generation time separately.

### Decision sources
Batch ui-16 item C. Two releases of unchanged Keeper plan 43899 carry the same generated time.

### State and ownership
The native Keeper retains the completed Generation in the snapshot cache (keeper_policy/refresh_preview/python/snapshot_cache/cache.rs); the signed disk copy is config.snapshot, default ~/.local/share/plangraph/plan.snapshot.json (keeper/config.py). The renderer can fall back to that local copy (keeper/cli_output_verbs.py::cmd_render). The publisher owns a last confirmed read stamp outside the release, paired to the rendered snapshot identity.

### Call paths
The Rust publisher confirms the rendered head with an authenticated small live snapshot request using `PG_TOKEN_FILE`. Missing credentials and failed reads produce one publisher log line. A valid response for that head advances the read stamp even when generated is unchanged. A failed or mismatched response preserves the previous observation for that snapshot. Stamp.tsx bases its 15 minute warning on keeper_read_at, shows “Last check unknown” until a read is confirmed, and puts the last plan change in the build stamp tooltip.

### Reuse
Use the Rust Keeper HTTP connection and the existing atomic writer. Keep the current renderer and the plan schema backward compatible.

### Tests
The live-page publisher's `web_stamp.rs` tests check the wire request, missing credentials, a refused read and re-publication of an old plan. ui/tests/shell.spec.ts checks distinct timestamps, the age warning and the pre-Telemetry header height at 1400, 1024 and 390 px.

### Non-goals
Changing Keeper snapshot generation or the local fallback language.

### Acceptance
An unchanged plan with a recent successful Keeper read stays fresh, and the same plan republished after a failed read retains its original read time.
