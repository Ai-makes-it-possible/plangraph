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

`agents.json` owns the runs and resource readings. The older plan agent list and fleet samples are fallbacks. The address keeps the agent grouping. Provider is the default with claude, codex, agy and opencode in that order. The published runtime places named agents under their provider. Runs with runtime `spawner-run` use their published model to identify the provider. A provider without agents shows its name in a quiet 28 px row.

Provider, Project, Type and All each count every reported agent once on readable hosts. Type groups agents by role and counts activity within each role. The other groupings count running agents by role and show separate activity counts for the remaining agents. Roles come from the published field. Fix runs count as writers, judge and research runs as reviewers, checks as testers, and orchestrate and drive runs as coordinators. Missing or unrecognised roles count as Not known.

Old records take precedence over silent records, and both take precedence over reported activity. Explicitly unknown activity has its own count, separate from unknown roles. A queued record with `wait: place` counts as waiting even when `state: unknown` reports unproven process liveness. An explicit waiting state counts as a wait even if the reason is missing. Older records can indicate a wait by the reason alone. A hand marks a group with linked work awaiting the owner, and opening the group reveals the link to the question. An event wait by itself carries no owner mark.

## Card behaviour

On an unread computer the card shows any retained runs with their old status. On readable computers, empty provider rows name providers with no runs. Open a group for agent names, models, state, run age and links to work. The age shown in the row and its details includes time spent waiting. Both views show the confirmed wait for a free place when liveness is unknown. Other explicitly unknown activity displays as Unknown, even with a leftover wait reason. The linked work in each compact run row shows the project name next to its mark and offers the full name on hover.

## Call paths

`ui/src/App.tsx::App` shows `ui/src/pages/NowPage.tsx::NowPage`, which draws `ui/src/model/now.ts::hostCards` of `ui/src/data/agents.ts::readAgents`.
`ui/src/pages/NowHost.tsx::NowHost` renders `ui/src/pages/NowAgents.tsx::NowAgents`. The group counts and run rows share `ui/src/model/agentSummary.ts::reportedActivity`.

## Reuse

`ui/src/model/details.ts::indexItems` to find items, `ui/src/model/jump.ts::jumpTo` for links, `ui/src/lib/format.ts::duration` for times.

## Silent runs

Added in batch ui-15: the collector publishes the role, the age of the last sign of life and whether it is older than the limit that the watchdog holds that run to (`src/plangraph/spawner/run_watchdog_limits.py`: the minutes of its card when set, else 25 minutes for implement and fix and 20 for the rest, widened by its route leg and by the measured table of its card class). The sign is the last activity of the record; a running writer that has printed nothing is silent since its launch; for a Claude session it is the later of its status and its newest transcript in any project folder. A host that was not read keeps its last runs, marked as old, on its card and in the tree.

## Tests

`ui/src/model/agentSummary.test.ts` verifies activity in all four groupings with synthetic agent records, including precedence, waits without reasons and records without states. `ui/tests/now.spec.ts` covers the same published data path in Chromium at 390, 1024 and 1440 px. The linked work fixture has a running Claude coordinator, a GPT coordinator with unknown activity and a leftover owner wait, a GPT coordinator waiting for the next event, and a queued GPT coordinator whose process liveness is unknown. The regression checks provider placement, project linkage, accessible counts, compact and expanded activity and age, tree wait reasons, the absence of an owner mark, and horizontal fit in each grouping.

`agent_view_signs_tests.rs` tests the sign of life and its limits against the watchdog.
The silent-writer test launches a real supervised process with plain confinement so it also runs without a systemd user manager.

## Non-goals

Collecting agent data beyond the published sources or steering or stopping agents.

## Acceptance

One card per host that the agent data names, with fleet data supplying its load by host ID. Without agent data, there is one card per host of the fleet data. Run rows show role or runtime, model, item and link, run age, state and last sign of life. On readable hosts, counts agree with reported activity and each grouping accounts for the same runs. A silent run is marked. An unread host shows the reason, the age of its last data and its last runs marked old. Failed sources are named. A missing or broken file gives a sentence.

Written by the implementer before the code; no separate design review ran.

### Resource history

Each card shows the computer name and agent count before the last 24 hours of processor, memory and disk use. Each line shares the time axis and scales from zero to allowance, or to the observed maximum. Unavailable readings leave gaps. Warning counts remain visible above the closed Details section, which contains the observed minimum, median and maximum, a progress bar for places used out of the allowance, machine totals and source and contact ages. The [resource history contract](WEB-NOW-RESOURCE-HISTORY.md) describes collection and retention.

## Agent tree wait reasons

`ui/src/model/nowTree.ts::trees` uses the same reported activity classification as the run rows. It shows a confirmed wait for a free place even when process liveness is unknown. Other wait reasons are suppressed for an explicit unknown state, including a leftover owner wait. The tree shows reasons for reported waits and legacy records that give a wait reason alone. Retained runs keep their old marker and show valid historical waits as “Was waiting for”.

`ui/src/model/nowTree.test.ts` verifies the published agent data path with a named Claude parent waiting for an event, a GPT child with unknown activity and a leftover owner wait, a GPT child queued for a free place, and a retained child whose build wait is old. It checks the tree shape, wait reasons and old markers.
