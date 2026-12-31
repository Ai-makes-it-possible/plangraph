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

`pg-spawnd agents-view` calls `agent_view.rs::execute`, which scans processes and passes them to `agent_view_inventory.rs::local`. The scan checks each agent's start time after the command line and again after reading its folder, input and environment. A recycled PID supplies no details to the earlier agent.

The collector reads all records before assigning rows. It pairs Claude workers with jobs by exact PID and start time. Direct roster keys take priority, followed by unique roster session matches and then job-record identities. Each worker and job can be paired once. If the roster probe confirms that a scanned worker has exited or the PID has been reused, the older scan is discarded.

A run or session record that identifies a paired worker uses that worker's job, even without a shared session ID. Otherwise records can share a row by session. Two jobs with distinct workers get separate rows even when they share a session. The row keeps the run's name and item, and the owning job and worker supply its state, wait, parent, folder and model. The scan supplies running time when the merged row has no record timestamp. A standalone job uses its job ID for the row digest on every scan.

A hand-started agent on a batch writer branch is counted as a writer. If its arguments and stdin supply no item, the collector reads the checkout's structured `BRIEF.md` assignment before falling back to the branch name.

## Reuse

`agent_view_liveness.rs` for the identities a record holds, `agent_view_projection.rs::project` and `mask_words` for publication, `agent_view_measure.rs` time limits untouched.

## Registered fleet roles

The producer can add a `fleet_role` object to a host-local session record in the
spawner state's `sessions/` directory. It must publish there explicitly when
its numbered launch spec lives under the routing state's `launch/sessions/`.
The optional object leaves existing session records compatible. Any record
with that field enters the role path, including a record with malformed role
data.

```json
{
  "name": "fixture-role",
  "seq": 7,
  "ts": 1000,
  "fleet_role": {
    "version": 1,
    "provider": "codex",
    "public_label": "Fleet coordinator",
    "lease_expires_ts": 1060,
    "activity": "event_wait",
    "holder": {"pid": 123, "start_time": 456, "boot_id": "fixture-boot"}
  }
}
```

The existing `name` is the private role key, `seq` is the positive launch
generation, and `ts` is the role's start in positive Unix seconds. The producer
must advance the generation on each takeover, publish atomically and renew the
exclusive expiry in Unix seconds only for the current holder. The holder uses
a positive Linux PID, its `/proc` start tick and the current boot ID. The
producer attests role ownership with the lease and the collector verifies the
exact process identity and live state from the process table. A common daemon
can hold multiple roles when it has separate registrations for them.
For a handoff between hosts, the producer retires the old host's lease before
publishing the new one. Each collector verifies only its own host.

The collector considers the greatest observed generation for each role.
Equivalent copies of that generation yield one row. A conflict, invalid or
ended record, expired lease or unverified holder at that generation suppresses
the row, even if an older lease would still qualify. An invalid generation
also suppresses the role when the record names its key. If a session file
cannot be read, the collector reports the sessions failure and withholds role
rows for the sample because the missing file could hold a newer generation.

The role row uses a digest of its host, private role key and generation as its ID.
The public provider is `codex` or `claude`, the public role is `coordinator`
and the age comes from `ts`. The producer supplies a curated public label of
up to 48 ASCII letters, digits, spaces or hyphens, with at least one letter or
digit. It passes through the existing projection and private-word mask. The
producer reports
`activity: "turn"` for running or `activity: "event_wait"` for waiting with
`wait: "next_event"`. Absent or unrecognized activity gives unknown state and
an empty wait. The row has `writer: false` and is independent of parent
inference. A verified role replaces a standalone process row when the provider,
PID and start tick match the scanned agent or its wrapper. An unrelated
ancestor cannot claim the agent. Only the explicit contract supplies role data.

The offline inventory tests use made session and process tables and mask the
published inventory across a turn boundary. The tracked Claude launcher
publishes a session ID and generation. Its launch lock ends with launch. The
event-wait lock has no numbered provider session or holder lease. A coordinator
lifecycle source that binds this evidence is needed for normal launcher
publication and the deployed Now comparison.

## Privacy

A row holds program, model, item key, start, the last name of the folder, and a name. A command line is read and never copied: model and item key pass a fixed shape. The shared account-name rule applies at every folder depth. A process folder immediately under an account directory can be someone's home, so the process row omits its name. A session name is taken only when a person or a peer gave it, or when it is derived from a folder that may be named. The item comes from a key in the arguments or in a brief that is the standard input, else from the branch.

## Tests

`agent_view_processes_tests.rs` on a made process tree through `agent_view_inventory.rs::local`: one row per agent for claude, codex, opencode, gemini with and without a record; helpers and servers give no row; a secret in an argument is not published. `ui/tests/now.spec.ts`: the hand-started row and the count of places taken by hand. All fail on the base.

`agent_view_job_tests.rs` covers matching from the roster and the job record, a reused PID, two workers of a shared session, a finished job with a live worker, and collection with an absent roster or a failed or partial scan. The process tests simulate PID reuse during the command-line and environment reads. The job ordering tests reverse the input order and check row ownership and relationships.

## Non-goals

Processes of agents on computers the collector does not reach; stopping or steering them.

## Acceptance

One row per agent for each program, with and without a record; helper processes and servers are no agents; no argument text leaves the computer; a process table that cannot be read in time fails only its own part, named with the reason.

Written by the implementer before the code; no separate design review ran.
