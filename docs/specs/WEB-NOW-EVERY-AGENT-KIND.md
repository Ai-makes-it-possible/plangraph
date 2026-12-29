# WEB-NOW-EVERY-AGENT-KIND

- plan_source. Batch brief ui-15, item WEB-NOW-EVERY-AGENT-KIND. SHA-256 of the item key 78d1c6ae5f2abb2c4736c659477ba477c68699169e743680abb85891127098c7
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. e10ec0ff473868d8968d05f1db21f18aec21572b47344ea03a1f92ee0b2f1a87
- tree SHA-256. 2ed20317a055161184c0e571d54520da873e3d93d70d11e5960bf28b10594f5c
- evidence_after_deploy. On each of the four computers, compare the rows of the Now page with the agent processes of that computer.

## Objective

One row per running agent of Claude, Codex, OpenCode, Gemini and agy, with or without a record of the spawner. A place counts whether the spawner or a hand took it.

## Decision sources

The item text of batch ui-15. Readings of 2026-12-24: hand-started `claude -p` writers and open Codex sessions were not listed.

## State and ownership

No new state. The records of the spawner stay the owner of its runs (`rust/pg-spawnd/src/agent_view.rs::local`). The process table of the computer is a second source, `processes`, read at collection time. One table in `agent_view_programs.rs` says which command is an agent and which is a helper.

## Call paths

`pg-spawnd agents-view` calls `agent_view.rs::execute`, scans the process table in `agent_view_processes.rs`, and assembles rows in `agent_view_inventory.rs::local`. Now reads these rows through the existing `agents.json` fields, including `started_by` for its count of agents started by hand.

### Claude job identity

- A worker recorded by PID and process start time in the roster or job takes precedence over a matching session name. When several jobs share a session, the job with the worker evidence supplies the row. A separate process that resumes the session gets its own row and counts as started by hand if it has no record.
- An open job without a recorded worker can use a unique session match. The collector uses the session file for that PID when its start time matches. An explicit UUID from `--session-id` or `--resume` can supply the session when the file cannot. A fork's resume argument names its source session.
- A recorded PID that has exited or has a later start time proves the old worker ended. The collector only uses negative process evidence for a job record older than the scan. Missing start times, unreadable commands, helpers and workers omitted by a scan leave open jobs `unknown` with their work and wait details. An unresolved terminal job is omitted unless there is positive evidence that its own worker lives. A proven live job stays visible as `waiting` when its job state says `done` or `stopped`.

## Reuse

`agent_view_liveness.rs` for the identities a record holds, `agent_view_projection.rs::project` and `mask_words` for publication, `agent_view_measure.rs` time limits untouched.

## Privacy

A row holds program, model, item key, start, the last name of the folder, and a name. A command line is read and never copied: model and item key pass a fixed shape. The shared account-name rule applies at every folder depth. A process folder immediately under an account directory can be someone's home, so the process row omits its name. A session name is taken only when a person or a peer gave it, or when it is derived from a folder that may be named. The item comes from a key in the arguments or in a brief that is the standard input, else from the branch.

## Tests

`agent_view_processes_tests.rs` uses a synthetic process tree through `agent_view_inventory.rs::local`. It covers every supported program, agent records, helper exclusion and command-line privacy. `agent_view_job_tests.rs` covers UUID arguments, incomplete scans, unresolved Claude identities and manual resumes after a worker dies. `ui/tests/now.spec.ts` covers the hand-started row and count.

## Non-goals

Processes of agents on computers the collector does not reach; stopping or steering them.

## Acceptance

One row per agent for each program, with and without a record; helper processes and servers are no agents; no argument text leaves the computer; a process table that cannot be read in time fails only its own part, named with the reason.

Written by the implementer before the code; no separate design review ran.
