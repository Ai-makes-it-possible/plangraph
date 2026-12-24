# LANDING-PROGRAM-STOPS-RUNS-NOBODY-NEEDS

- plan_source. `plangraph:LANDING-PROGRAM-STOPS-RUNS-NOBODY-NEEDS`, answer of the owner of 2026-12-24, D-7745. SHA-256 609cd8c2d9ff677fb9e75fd0acb9a60da15655f9b9033cdd46b152a4e4d2f04f (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. bc6c6ac33ec80b719d4f64b67320616e14f4041a98488a5716a5ae008ab89482
- tree SHA-256. 4b75ecec55df5814c464c55767087728a211b2f1e9feb2016adeaee045594e4a
- evidence_after_deploy. One day of `~/.local/state/plangraph/land-queue/stops.jsonl` in mode `act`: each line names run, head and reason, and no line names the head commit of a group that stood in the queue at that time.

## Dispatch prerequisites

- Item plangraph:LANDING-PROGRAM-QUEUES-VOTED-GREEN-HEADS
- Held at dispatch false

## Objective

A step of `plangraph land-queue tick` stops GitHub test runs whose result is thrown away. It never stops the run of a group that stands in the queue.

| Run | Stopped when | Reason word |
| --- | --- | --- |
| event `merge_group` | its `head_sha` is the head commit of no queue entry and is not on `main` | `group-dropped` |
| event `pull_request` | an open pull request has this head branch and none of the open ones has this `head_sha` | `older-head` |
| event `pull_request` | at least one pull request has this head branch and none is open | `pull-closed` |

Every other event is never stopped: `push` (so every run on `main`), `schedule`, `workflow_dispatch`, `release` and any new one. This is an allow list in the code.

## Decision sources

- D-7745: agents may stop GitHub test runs. It is the one exception to D-7449.
- D-7449: never cancel a run of the merge queue.
- Decided: it is no program of its own and has no unit of its own. It runs after the queueing step of the same tick, under the same mode. In the shadow it logs what it would stop and stops nothing.
- Decided: a `merge_group` run whose commit is on `main` belongs to a merged group, not a dropped one. It is left alone, because `main` reuses the results of the merge run.
- Decided: pull requests of a run are found by the run's head repository owner and `head_branch` (`pulls?state=all&head=OWNER:BRANCH`), not by the run's `pull_requests` field, which is empty for a closed one. No pull request found means not stopped.
- Decided: a run is identified by run id and attempt. An accepted stop is not sent again. A refused stop is logged and tried again at the next tick.

## State and ownership

- `~/.local/state/plangraph/land-queue/stops.jsonl` holds one line per stop: time, mode, run id, attempt, head, reason, and `stopped`, `would-stop` or `refused` with the text of GitHub.
- A refused stop never reads as stopped.
- What cannot be read is not stopped: the run list, the queue, the pull request lookup, the answer to "is it on main". Each is listed as an unreadable source in `last.json`, so the one alarm of the first part covers it.

## Call paths

- E1. `land_queue::run` calls `land_queue::stop::step` after the queueing step. It lists runs of status `queued`, `in_progress`, `waiting`, `pending` and `requested`, picks candidates with the pure function `candidates`, and for each one reads the queue (`pull_requests_github::merge_queue_commits`) and the pull requests again right before it calls `Github::run_verb(run, "cancel")`. A candidate that no longer matches is skipped.

## Reuse

- `ci_watch::github::{Github, Gh}`: `inventory` for the run list, `run_verb` for the stop.
- `pull_requests_github::merge_queue_commits`.
- The mode, the state folder, the unreadable list and the alarm of LANDING-PROGRAM-QUEUES-VOTED-GREEN-HEADS.

## The other part of the program

LANDING-PROGRAM-QUEUES-VOTED-GREEN-HEADS owns the command, the reading of pull requests and queue for queueing, the judgement, the enqueue, the timer and the alarm. This item owns only the stop step, its log and the changed sentence in `AGENTS.md`.

## AGENTS.md

In "Branches and landing", replace "Never cancel or partly rerun a merge-group run." with: "Never cancel or partly rerun the merge-group run of a group that stands in the queue. Only the landing program stops runs whose result is thrown away: of a group that left the queue, of an older head, of a closed pull request (D-7745)." Add the same three kinds to `docs/land-queue.md`.

## Tests

All tests are in `rust/plangraph-cli/src/land_queue/stop_tests.rs`, with a fake `Github` that records each stop. They fail today, because the module does not exist.

- X1. E1, changed. cargo target plangraph-cli::land_queue::stop_tests::the_three_kinds_are_stopped_once_with_their_reason. Asserts B1's stops over two ticks.
- X2. E1, changed. cargo target plangraph-cli::land_queue::stop_tests::queued_groups_newest_heads_main_and_scheduled_runs_stay. Asserts B2's kept runs, a merged group and a branch without a pull request included.
- X3. E1, changed. cargo target plangraph-cli::land_queue::stop_tests::nothing_is_stopped_on_an_unreadable_queue_or_pull_request. Asserts B3's rule.
- X4. E1, changed. cargo target plangraph-cli::land_queue::stop_tests::a_group_back_in_the_queue_at_the_second_reading_stays. Asserts B4's second reading.
- X5. E1, changed. cargo target plangraph-cli::land_queue::stop_tests::a_refused_stop_is_not_reported_as_stopped. Asserts B5's log line.

## Non-goals

- Rerunning a run, removing a queue entry, stopping single jobs.
- Stopping runs in another repository.
- A change of a workflow file.

## Acceptance

Command for X1 to X5: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- land_queue::stop`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A run of a dropped group, of an older head and of a closed pull request is stopped once with its reason. | X1 |
| B2 | E1 | Runs of queued and merged groups, of newest heads, on main and scheduled runs are not stopped. | X2 |
| B3 | E1 | An unreadable queue or pull request stops nothing. | X3 |
| B4 | E1 | A group that is back in the queue is not stopped. | X4 |
| B5 | E1 | A refused stop raises no false success. | X5 |
| B6 | E1 | One day of the live log shows each stopped run with its reason and none of a queued group. | judged: needs real runs / every line has run, head and reason and no head was queued at its time / `stops.jsonl` beside the queue readings in `last.json` |
