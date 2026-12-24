# WEB-NOW-TREE-AND-WAIT-REASON

- plan_source. Batch brief ui-15, item WEB-NOW-TREE-AND-WAIT-REASON. SHA-256 of the item key eb343ebeaa852e9e93b0679bcc60800be4530d19eac846d0fe88e48c7c5a9f71
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. 2a3ed3c45ab76fc54813317249eadb962e672fa5631858267c9a6851a30a2acd
- tree SHA-256. 6d7a0be8787a0bad446a8c5332ec65f1bb2227198ec7c94ccd829b2dd302890f
- evidence_after_deploy. On the live page the running sessions show their writers and seats below them, each waiting one with a reason.

## Objective

A tree of who started whom, also across computers, and for each waiting agent what it waits for.

## Decision sources

The item text of batch ui-15.

## State and ownership

The parent is the `parent_session` of a record (spawner card, hand-registered session), else the nearest agent above the process, else the listed session that `CLAUDE_CODE_SESSION_ID` of the process names (a start detached from its session). Of an environment only that variable is read, and only its matching parent's name is published. A parent seen once is kept from the last published file, so it is known after it ended. No new record field.

## Call paths

The scan of `agent_view_processes.rs` gives ancestors and descendants; `agent_view_waits.rs` turns them into one wait word, beside the record's own; `ui/src/model/nowTree.ts` draws the tree from the parent names of all computers.

## Reuse

The session registry of Claude and the job state for a question to the owner; run records for queued runs and for the role of an awaited run.

## Decisions

Wait words come from facts only, never from text the agent wrote: owner (the session or job asks, or an attended session is idle with nothing below it), place (queued), review or run (an awaited run), tests, build, ci, merge_queue (a child command), agents (only agents below it run). Where several hold, the first of owner, merge_queue, ci, review or run, tests, build, agents.

## Tests

`ui/src/model/nowTree.test.ts`: a tree over two computers, no parent, an ended parent. `agent_view_waits_tests.rs`: parents and each wait word from a made process tree or record. All fail on the base.

## Non-goals

Waits that no process or record shows; history of the tree.

## Acceptance

Running sessions show their writers and seats below them; each waiting one names a reason from a fact.

Written by the implementer before the code; no separate design review ran.
