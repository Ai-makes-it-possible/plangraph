---
name: efficiency-review
description: Read the speed and cost telemetry and compare a window with the previous day and the previous 7 days. Use when someone asks why items take long to land, where tokens, money or CI time go, or whether the pipeline got faster or slower.
---

Read, compare and report. Telemetry collection and efficiency decisions stay with their
owners; this skill changes no code and no configuration.

## Not this skill

- One slow function, test or build: `profiling`, `test-coverage`, `rust-builds`.
- Measuring the effect of one change you make: `evidence-acquisition`.
- Whether an accepted plan reaches production and the running agents: `plangraph-oversight`.

## Windows

1. Take a completed UTC window, by default yesterday 00:00 to 24:00. Label a window that
   includes today as partial and compare it only with the same clock hours of other days.
2. Compare it with the previous day and with the median of the previous 7 days, each the
   same clock window.
3. Note when each source was read. A source that cannot be read, is truncated or has no
   value is `missing`, with its count; never print it as zero.

Below, `SINCE` and `UNTIL` are RFC 3339 UTC instants and `DAY` is `YYYY-MM-DD`.

## Sources

| What | Command | Read | Missing when |
|---|---|---|---|
| merged PRs, create to merge (minutes) | `gh pr list --state merged --limit 500 --search "merged:SINCE..UNTIL" --json number,createdAt,mergedAt` | count, median, maximum | 500 rows came back: narrow the window |
| the same as a series | `pg-telemetry ingest --repo OWNER/NAME`, `pg-telemetry daily --repo OWNER/NAME --day DAY`, then `telemetry.baseline_daily` | `metric`, `value`, `unknown` | `value` is NULL, or the schema is not set up |
| landing stages | `plangraph landing report OWNER/REPO --day DAY`, `plangraph landing report OWNER/REPO BATCH` | stage durations, milestones | no stage rows |
| local train timeline | `plangraph land-timeline report --last 20` | writer done to merge, critical path, idle, bottleneck | no ledger on this host |
| claims, reviews, closes | `plangraph keeper events --since SEQ --limit 500` | `ts`, `type`, `key` | the cursor does not reach the window |
| waiting now | `plangraph baseline --keeper-only --since SINCE` | ready, starved and stalled items | the command fails |
| writer and review runs | `pg-spawnd runs --changed-since CURSOR`, repeat with `next_cursor` while `more` | `role`, `started`, `ended`, `status`, `reason` | a host whose state was not read |
| run tokens per day | `pg-spawnd ledger-report STATE_DIR/runs` | `runs`, `tokens`, `wall_minutes` | the `_unknown` counts; interrupted runs have no row |
| Claude usage by role | `pg-usage --census --since SINCE --until UNTIL --projects ROOT/projects` | weighted tokens, tokens per merged PR | `status: no result` |
| CI runs | `gh run list --workflow tests.yml --created "SINCE..UNTIL" --limit 500 --json databaseId,attempt,event,conclusion,createdAt,updatedAt` | run minutes, red and cancelled share | 500 rows came back |
| commits and items per day | `plangraph throughput report FORGE_REPO` | observed seconds per bucket | hours not collected |
| the closed week | `plangraph five-numbers OWNER/REPO EVIDENCE_DIR` | cost per item, time to merge | under 168 collected hours |

Run the census once for every Claude configuration root on every host, and the run
commands on every host that runs writers or reviewers. Name each root and host not read.

## Split the time of a PR

Take median minutes per stage, each from the two timestamps that bound it:

| Stage | From, to |
|---|---|
| waiting for a claim | item ready, claim |
| waiting for queue and host | claim, run `started` |
| writer | run `started`, `ended` for role `implement` |
| review rounds | per round for role `review`; also count the rounds |
| CI | run created, updated |
| GO, merge, deploy | the landing report's stage rows |

Waiting is the first two rows and every gap between stages. A stage without both
timestamps is missing; do not spread its time over the others.

## Split the cost

Per model family and role (writer, reviewer, orchestrator): tokens from the run ledger
and the census, CI minutes from the CI runs. Report failed runs and runs without a commit
(`writer_no_changes` in `reason`) as shares of all runs; their tokens are cost without a result.

## Turn findings into work

Every figure carries its source. A cause without a source and a number is an experiment:
write its measurement plan instead of claiming it. Each gap found becomes a keeper item,
or an incident on one, in the same turn (`keeper-item`), including every missing source
that would have answered the question.

## Report

At most 12 lines, in this shape:

```
Window UTC (complete|partial) | previous day | 7-day median; read at
Merged: N (prev N, median N)
Create to merge, minutes: median M (prev, median), max
Waiting: claim, queue+host
Writer and review: minutes, rounds
CI, GO, merge, deploy: minutes
Failed runs %, no-commit %
Tokens by family and role; CI minutes
Missing: source (count), root or host
Largest cause: figure, source, command
Items filed: keys
```

## Example

The shape only; `<n>` marks a figure that a reading must take from a command above.

```
Window UTC <DAY> 00:00-24:00 (complete) | <DAY-1> | median of <DAY-7>..<DAY-1>; read <time>
Merged: <n> (prev <n>, median <n>)
Create to merge, minutes: median <n> (prev <n>, median <n>), max <n>
Waiting: claim <n>, queue+host <n>
Writer and review: <n> and <n> minutes, <n> rounds
CI <n>, GO <n>, merge <n>, deploy missing
Failed runs <n>%, no-commit <n>%
Tokens: GPT writer <n>, Claude orchestrator <n>, review <n>; CI <n> minutes
Missing: deploy stage, census root on 1 host
Largest cause: waiting <n> of <n> minutes (landing report)
Items filed: <keys>
```
