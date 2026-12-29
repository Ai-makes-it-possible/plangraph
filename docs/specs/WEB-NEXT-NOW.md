# WEB-NEXT-NOW

- plan_source. Batch brief ui-15, item WEB-NEXT-NOW. SHA-256 of the item key e11425e08c0d456739d7627cd4a493aca11c60308a8ba65298469b604f5ac68b
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. f01aececc468d7c44be48820d9c8cd684fa39e2cacf2a3693d8938ff9c4a270e
- tree SHA-256. f68a5e216a2893795859c721bcf557028c741770058f9210de9bc02a73c6105d
- evidence_after_deploy. Open the Now page of the live data and compare one host with the spawner's list.

## Objective

The Now page shows what runs on each host and what was not read.

## Decision sources

The owner's choice of React and TypeScript below `ui/` (D-7467), the item text of batch UI-4 and its done text as read again in batch ui-15.

## State and ownership

`agents.json` owns the runs and resource readings. The older plan agent list and fleet samples are fallbacks. The address keeps the agent grouping. Provider is the default with claude, codex, agy and opencode in that order. Project, Type and All count the same agents in different rows. A provider without agents shows its name in a quiet 28 px row. Icons distinguish waits, silence and old readings. A hand marks a group with work awaiting the owner, and opening the group reveals the link to the question. Roles come from the published field. Fix runs count as writers, judge and research runs as reviewers, checks as testers, and orchestrate and drive runs as coordinators. Missing or unrecognised roles count as Not known. Open a group for agent names, models, state, running time and links to work.

## Card behaviour

On an unread computer the card shows any retained runs with their old status. On readable computers, empty provider rows name providers with no runs. The linked work in each compact run row shows the project name next to its mark and offers the full name on hover.

## Call paths

`ui/src/App.tsx::App` shows `ui/src/pages/NowPage.tsx::NowPage`, which draws `ui/src/model/now.ts::hostCards` of `ui/src/data/agents.ts::readAgents`.

When owner batch publication is enabled, Now lists the last 48 hours of batches and older unresolved waits and breaks alongside the host cards. Broken and waiting batches appear first. Each batch identifies its first broken stage. Each batch shows eight stages with Done, Running, Waiting, Broken or Missing states, plus timestamps and proof links where available. The Now model translates known reason codes into readable labels and displays other batch reasons as reported.

## Reuse

`ui/src/model/details.ts::indexItems` to find items, `ui/src/model/jump.ts::jumpTo` for links, `ui/src/lib/format.ts::duration` for times.

## Silent runs

Added in batch ui-15: the collector publishes the role, the age of the last sign of life and whether it is older than the limit that the watchdog holds that run to (`src/plangraph/spawner/run_watchdog_limits.py`: the minutes of its card when set, else 25 minutes for implement and fix and 20 for the rest, widened by its route leg and by the measured table of its card class). The sign is the last activity of the record; a running writer that has printed nothing is silent since its launch; for a Claude session it is the later of its status and its newest transcript in any project folder. A host that was not read keeps its last runs, marked as old, on its card and in the tree.

## Tests

`ui/tests/now.spec.ts` (Playwright, three sizes); `agent_view_signs_tests.rs` for the sign of life and the limits, which it holds to the watchdog's line.
The silent-writer test launches a real supervised process with plain confinement so it also runs without a systemd user manager.

## Non-goals

Collecting agent data beyond the published sources or steering or stopping agents.

## Acceptance

One card per host that the agent data names, the fleet data then giving only its load by host id, or else one per host of the fleet data; runs with role or runtime, model, item and link, running time, state and last sign of life; a silent run is marked; an unread host shows the reason, the age of its last data and its last runs marked old; failed sources named; a missing or broken file gives a sentence.

Written by the implementer before the code; no separate design review ran.

### Resource history

Each card shows the computer name and agent count before the last 24 hours of processor, memory and disk use. Each line shares the time axis and scales from zero to allowance, or to the observed maximum. Unavailable readings leave gaps. Warning counts remain visible above the closed Details section, which contains the observed minimum, median and maximum, a progress bar for places used out of the allowance, machine totals and source and contact ages. The [resource history contract](WEB-NOW-RESOURCE-HISTORY.md) describes collection and retention.
