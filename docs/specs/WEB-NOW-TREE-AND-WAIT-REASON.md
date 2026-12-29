# WEB-NOW-TREE-AND-WAIT-REASON

- plan_source. Batch brief ui-15, item WEB-NOW-TREE-AND-WAIT-REASON. SHA-256 of the item key eb343ebeaa852e9e93b0679bcc60800be4530d19eac846d0fe88e48c7c5a9f71
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. 47cd4debe6c4711fc54b2b14236c2605a2a3d44cedba4ec483df2e45d35d8b88
- tree SHA-256. 39987b415e552f6b4886b2399dc744c395fc5701bc4d1e8030205b70e6a6bf98
- evidence_after_deploy. On the live page the running sessions show their writers and seats below them, each waiting one with a reason.

## Objective

The closed Who started whom section below the Now cards gives the number of trees and warnings. Open it to see who started whom across computers and what each waiting agent waits for.

## Decision sources

The item text of batch ui-15.

## State and ownership

The parent is the `parent_session` of a record (spawner card, hand-registered session), else the nearest agent above the process, else the single listed row for the session named by `CLAUDE_CODE_SESSION_ID` (a start detached from its session). If two rows share that session, the environment alone leaves the parent unset. Of an environment only that variable is read, and only the matching parent's name and id are published. An id is a short digest of the run or session ID, the standalone Claude job ID, or the process number with its start time, so two agents of one name stay apart and a number used again is another agent. A parent seen once is kept from the last published file for the agent with that id, so it is known after it ended. No new record field.

## Call paths

The scan of `agent_view_processes.rs` gives ancestors and descendants; `agent_view_waits.rs` turns them into one wait word, beside the record's own; `ui/src/model/nowTree.ts` draws the tree over all computers: a parent is found by its id on the child's computer, else by its name where one listed agent has it. Where several have it the child stands below an entry that says so. A run of a computer that was not read says that it is old.

## Reuse

The session registry of Claude and the job state for a question to the owner; run records for queued runs and for the role of an awaited run.

## Decisions

Wait words come from facts only, never from text the agent wrote: owner (the session or job asks, or an attended session is idle with nothing below it), place (queued), review or run (an awaited run), tests, build, ci, merge_queue (a child command), agents (only agents below it run). Where several hold, the first of owner, merge_queue, ci, review or run, tests, build, agents.

A blocked Claude job records an owner wait even if its liveness is unknown. When no exact process match owns a shared session row, an unverified job can fill an otherwise empty wait. An exact match takes the wait and parent from its own job and worker.

## Tests

`ui/src/model/nowTree.test.ts`: a tree over two computers, no parent, an ended parent. `agent_view_waits_tests.rs`: parents and each wait word from a made process tree or record. All fail on the base.

`agents_view_rows_cli.rs` checks owner waits from blocked jobs with absent or invalid rosters, including a job that shares a session row.

`settings_models_cli.rs` checks that an empty process scan can make a computer readable
even with a broken run source. Its writer places still use the time of the computer's
answer, and its models are unknown.

## Non-goals

Waits that no process or record shows; history of the tree.

## Acceptance

Running sessions show their writers and seats below them; each waiting one names a reason from a fact.

Written by the implementer before the code; no separate design review ran.
