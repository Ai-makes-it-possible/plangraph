# WEB-NEXT-NOW

- plan_source. Batch brief ui-15, item WEB-NEXT-NOW. SHA-256 of the item key e11425e08c0d456739d7627cd4a493aca11c60308a8ba65298469b604f5ac68b
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. 05428c9df75a8f57b5c32775d68a120dae4710532584ca9142d0dc6510f8a538
- tree SHA-256. f6c72e5513dab4585e88bef63edd478c2bf30f2eb348579fb034093d54679c4a
- evidence_after_deploy. Open the Now page of the live data and compare one host with the spawner's list.

## Objective

The Now page shows what runs on each host and what was not read.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467), the item text of batch UI-4 and its done text as read again in batch ui-15.

## State and ownership

No state is stored. `agents.json` owns the runs; without it `plan.json.agents_view` is shown. Load, memory and disk come from `plan.json.fleet`, matched by host name.

## Call paths

`ui/src/App.tsx::App` shows `ui/src/pages/NowPage.tsx::NowPage`, which draws `ui/src/model/now.ts::hostCards` of `ui/src/data/agents.ts::readAgents`.

## Reuse

`ui/src/model/details.ts::indexItems` to find items, `ui/src/model/jump.ts::jumpTo` for links, `ui/src/lib/format.ts::duration` for times.

## Silent runs

Added in batch ui-15: the collector publishes the role, the age of the last sign of life and whether it is older than the watchdog limit of that role (`src/plangraph/spawner/run_watchdog_limits.py`: 25 minutes for implement and fix, else 20). The sign is the last activity of the record, or for a Claude session the later of its status and its transcript. A host that was not read keeps its last runs, marked as old.

## Tests

`ui/tests/now.spec.ts` (Playwright, three sizes); `agent_view_signs_tests.rs` for the sign of life and the limits, which it holds to the watchdog's line.

## Non-goals

Collecting agent data beyond the two sources; steering or stopping agents; history.

## Acceptance

One card per host that the agent data names, the fleet data then giving only its load by host id, or else one per host of the fleet data; runs with role or runtime, model, item and link, running time, state and last sign of life; a silent run is marked; an unread host shows the reason, the age of its last data and its last runs marked old; failed sources named; a missing or broken file gives a sentence.

Written by the implementer before the code; no separate design review ran.
