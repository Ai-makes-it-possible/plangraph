# WEB-NOW-EVERY-AGENT-KIND

- plan_source. Batch brief ui-15, item WEB-NOW-EVERY-AGENT-KIND. SHA-256 of the item key 78d1c6ae5f2abb2c4736c659477ba477c68699169e743680abb85891127098c7
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. e10ec0ff473868d8968d05f1db21f18aec21572b47344ea03a1f92ee0b2f1a87
- tree SHA-256. 2ed20317a055161184c0e571d54520da873e3d93d70d11e5960bf28b10594f5c
- evidence_after_deploy. On each of the four computers, compare the rows of the Now page with the agent processes of that computer.

## Objective

One row per running agent of Claude, Codex, OpenCode, Gemini and agy, with or without a record of the spawner. A place counts whether the spawner or a hand took it. A hand-started agent on a batch writer branch gets the implement role.

## Decision sources

The item text of batch ui-15. Readings of 2026-12-24: hand-started `claude -p` writers and open Codex sessions were not listed.

## State and ownership

No new state. The records of the spawner stay the owner of its runs (`rust/pg-spawnd/src/agent_view_inventory.rs::collect`). The process table of the computer is a second source, `processes`, read at collection time. A process can exit while the scan is reading it. If a required entry fails to read and the process is still present, the view reports the process source failure. One table in `agent_view_programs.rs` says which command is an agent and which is a helper.

The process scan treats Unix `ESRCH` as a process exit. On every build target, a missing entry is treated as an exit when the process directory has disappeared.

## Call paths

`pg-spawnd agents-view` -> `agent_view.rs::execute` -> the scan in `agent_view_processes.rs` -> `agent_view_inventory.rs::collect`, which joins each process to a record by the recorded process identity or by the Claude session id and adds a row for each process without one.

## Reuse

`agent_view_liveness.rs` for the identities a record holds, `agent_view_projection.rs::project` and `mask_words` for publication, `agent_view_measure.rs` time limits untouched.

## Privacy

A row holds program, model, item key, start, the last name of the folder, and a name. A command line is read and never copied: model and item key pass a fixed shape. The shared account-name rule applies at every folder depth. A process folder immediately under an account directory can be someone's home, so the process row omits its name. A session name is taken only when a person or a peer gave it, or when it is derived from a folder that may be named. The item comes from a key in the arguments or in a brief that is the standard input, else from the branch. The process scan and harness summaries share the bounded metadata reader and recognize the same structured brief assignments.

## Tests

`agent_view_processes_tests.rs` on a made process tree through `agent_view_inventory.rs::collect`: one row per agent for claude, codex, opencode, gemini with and without a record; helpers and servers give no row; a secret in an argument is not published. `ui/tests/now.spec.ts`: the hand-started row and the count of places taken by hand. All fail on the base.

## Non-goals

Processes of agents on computers the collector does not reach; stopping or steering them.

## Acceptance

One row per agent for each program, with and without a record; helper processes and servers are no agents; no argument text leaves the computer; a process table that cannot be read in time fails only its own part, named with the reason.

Written by the implementer before the code; no separate design review ran.
