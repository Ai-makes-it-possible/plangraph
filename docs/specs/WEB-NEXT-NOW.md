# WEB-NEXT-NOW

- plan_source. Batch brief UI-4, item WEB-NEXT-NOW. SHA-256 of the item key 4de73dad58762383ae6e24497c7ce481cb72abfd6e0d86a64f5e61f456710863
- base commit. b28f2bd044ea504f503ce3db4ed796c3e5d58347
- card SHA-256. 61a1bf9f774e215cbc35b2ed61a9246e14c9887262f6f05e247635eae9fed847
- tree SHA-256. 2bda08105f7ceacabcc2a2150b8086258be9ee9e515d78c77063b84def76e190
- evidence_after_deploy. Open the Now page of the live data and compare one host with the spawner's list.

## Objective

The Now page shows what runs on each host and what was not read.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467) and the item text of batch UI-4.

## State and ownership

No state is stored. `agents.json` owns the runs; without it `plan.json.agents_view` is shown. Load, memory and disk come from `plan.json.fleet`, matched by host name.

## Call paths

`ui/src/App.tsx::App` shows `ui/src/pages/NowPage.tsx::NowPage`, which draws `ui/src/model/now.ts::hostCards` of `ui/src/data/agents.ts::readAgents`.

## Reuse

`ui/src/model/details.ts::indexItems` to find items, `ui/src/model/jump.ts::jumpTo` for links, `ui/src/lib/format.ts::duration` for times.

## Tests

`ui/src/model/now.test.ts` (Vitest), `ui/tests/now.spec.ts` (Playwright, three sizes).

## Non-goals

Collecting agent data; steering or stopping agents; history.

## Acceptance

One card per host that the agent data names, the fleet data then giving only its load by host id, or else one per host of the fleet data; runs with role or runtime, model, item and link, running time and state; an unread host shows the reason and the age of its last data; failed sources named; a dash where the plan holds no load; a missing or broken file gives a sentence.

Written by the implementer together with the change; no separate design review ran.
