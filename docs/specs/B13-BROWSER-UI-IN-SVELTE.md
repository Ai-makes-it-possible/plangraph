# B13-BROWSER-UI-IN-SVELTE

- plan_source. Supplied item contract, 21 December at 12.33 UTC. SHA-256 of supplied title 8a2e745041669ccdf2e417fb5493026d0aa750e19f1e5e08108faab76470b07a
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 6a231980d13b1324769b6052e8ae6a0311402a0c059d4741f4aa55d2ec50c164
- tree SHA-256. b3354b271a66e62e0000015b9471f8c6a8c9cb4b101cd063b54b952485a637e5
- evidence_after_deploy. Attach both-route fixture proof and, after all staged cards, Playwright view parity and old UI retirement evidence.

## Objective

Port the browser UI to a static SvelteKit SPA at /next/, ship it alongside the export page, and retire the export UI after verified parity.

## Decision sources

The 3 December operator order selects SvelteKit, TypeScript under `ui/`, a static SPA and page-by-page replacement after B10. The language gate is independently enforced by `rust/pg-policy/src/lib.rs::check`. The current `tools/new_code_allowlist.txt` has no B13 exception, and this brief supplies no indexed operator D-id for one. Block dispatch until the operator decision is indexed on the protected base and the narrowly scoped allowlist entries have landed in a separate prerequisite. The older RT-P3-SVELTE item is the predecessor. Its functional parity contract in `docs/plans/ui/2026-10-17-ui-plan.yaml:259` and `docs/ui/VIEWS.md` still supplies acceptance. Its rollout target changes to the parallel prefix in B13. The branch's standalone B13 type spike and settings host fixture are reference material and do not establish B10 availability. `rust/pg-spawnd/src/settings_web.rs::run` already serves the settings export from the Rust binary.

## State and ownership

B10 Keeper owns canonical API, authorization, mutation results and event cursors. The SPA owns ephemeral navigation and subscription state. Generate the typed client from the accepted OpenAPI artifact and fail CI/development checks on drift. Never use mock data in production views. Serve immutable JS/CSS by exact file and status, and the SPA shell for recognized direct routes. Keep user identity and session rules enforced by the Keeper contract. Apply SSE updates or refresh from canonical state on reconnect or discontinuity; close subscriptions on teardown.

## Call paths

Use the existing settings host as the provisional Rust serving entry. Serve the configured static build and `/next/` deep links beside the existing export. If B10 requires a same-origin proxy, use its documented routes/auth and preserve query, HTTP status, empty response and SSE streaming. Keep the base host/origin checks around existing settings mutations. After the shell slice, use bounded follow-on cards for Sidebar + Graph, Details + Table, Needs You, Decisions, Activity + Progress, Knowledge, Fleet, Settings, and final removal. Each page card owns the exact Svelte routes, stores, fixture, Vitest and Playwright files and links to the corresponding `docs/ui/VIEWS.md` section. Use status and navigation states with real information; retain no duplicate source for Keeper API definitions.

- E1. Rust settings HTTP host.

## Reuse

Use `rust/pg-spawnd/src/settings_web.rs::handle` as the server integration point within the same module hierarchy. Reuse the old view contract and fixture expectations in `docs/ui/VIEWS.md` and the existing browser suites. Generate the client from B10 rather than transcribing API fields. The static build requires Node tooling at build time only. The `ui/package.json` test script runs the strict Svelte and TypeScript check, Vitest, and Playwright in order and propagates each failed exit.

## Tests

- X1. E1, changed. cargo target settings_web_next::settings_web_serves_parallel_ui_and_keeper. Asserts B1's observable result. File rust/pg-spawnd/tests/settings_web_next.rs — new.
- E2. new — ui/src/lib/keeper/client.test.ts — `generated client and event transport`. Exercise generated types, representative Keeper errors, empty response, SSE reconnect and subscription teardown against deterministic fixtures.
- E3. new — ui/tests/parallel-shell.spec.ts — `parallel browser shell preserves old export`. Use Playwright to open both old and new modes and inspect shared shell, keyboard/navigation flow, build stamp and direct route. The current host has no /next/ bundle.


## Non-goals

The foundation card leaves B10 ownership and old export retirement to their respective ordered work. Page cards must keep old view parity assertions during coexistence.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Run `settings-web` with a fixture static bundle and Keeper. Assert direct SPA routes, asset errors, old export, forwarding of query/auth and refusal of a backend without the required B10 contract. | X1 |
| B2 | E2 | Exercise generated types, representative Keeper errors, empty response, SSE reconnect and subscription teardown against deterministic fixtures. | judged: frontend runner emits the receipt / the named browser or unit check passes / npm test output |
| B3 | E3 | Use Playwright to open both old and new modes and inspect shared shell, keyboard/navigation flow, build stamp and direct route. The current host has no /next/ bundle. | judged: frontend runner emits the receipt / the named browser or unit check passes / npm test output |

Accept the foundation only after B10 and Q1. The card requires the proposed TypeScript and config allowances on HEAD before the build checks. Verify each blocked source path against the committed allowlist and record both the base operator D-id and the native language-gate receipt for the implementation range. The prerequisite owns all policy file edits. If it lands narrower patterns, rebase the card probes to those exact entries before dispatch. Accept B13 when a complete view-matrix run shows browser parity and the final cleanup card retires the old UI with fallback verified. Keep the initial foundation files as this card's write set. Define exact later write sets before each page dispatch.

Run the card check. Test rows X1, E2, E3 appear in the card command and tree.

The docs-map row denotes the content-derived mapping file. Resolve its canonical path from the new source rule and freeze the exact path in the dispatch card when the source grouping is settled.

## Questions

- Q1. Which B10 endpoint and OpenAPI artifact are the deployment contract? Default: wait for the accepted Rust Keeper contract and integrate its own routes and SSE semantics. Option B: authorize a same-origin forwarding contract as a B10 adjunct first.
- Q2. How will the Rust host receive the static bundle? Default: deploy a configured build directory beside the existing export during rollout. Option B: embed the reproducible build in the release binary through a separately approved build dependency and packaging card.
- Q3. Which operator D-id permits the blocked frontend source paths? Default: record the 3 December language choice in a numbered ruling and land separate allowances for UI TypeScript under `ui/` and the exact Svelte config path. Option B: authorize only the current named source paths and add approved allowances alongside later page prerequisites.
