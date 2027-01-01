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

The existing session registry also holds the launcher-owned role leases described below. The records of the spawner stay the owner of its runs (`rust/pg-spawnd/src/agent_view.rs::local`). The process table of the computer is a second source, `processes`, read at collection time. One table in `agent_view_programs.rs` says which command is an agent and which is a helper.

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
For a handoff between hosts, the launchers must wait for retirement or expiry of
the old host's lease before registering on the destination. Each collector
verifies only its own host.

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

### Linux coordinator launcher

The long-lived Bash launcher starts `pg-spawnd fleet-role-register` after taking
its exclusive flock on fd 9. It passes the existing spawner state directory,
the exact lock path used to open fd 9, the provider, and a curated public label.
The first stdin line is the stable private key. Reuse the same key across
restarts of the same role. Choose separate keys for separate roles, including
roles that share an app server. Use a nonempty UTF-8 key of up to 256 bytes
without control characters. Keep shell tracing disabled around this interface.

The publisher checks its actual parent PID and Linux start tick, reads the boot
ID, and checks the parent's fd 9 against the supplied lock inode and its
exclusive flock. It checks without opening the launcher descriptor. Every
key has a dedicated lock in the session registry. That lock serializes
registration, renewal and retirement for that key on the host. The publisher
atomically advances the prior generation on takeover. It renews every five
seconds with at most fifteen seconds of lease remaining. Closed input, lost
authority or invalid activity retire the generation. If the publisher dies
before retirement, the collector still checks the holder and lease expiry.
Keep the retired record for the next generation. An unreadable previous record
or invalid generation blocks that key's publication.

The publisher starts at unknown and acknowledges registration and each explicit
activity line with `ok` after the write. The pipe is local to the launcher. The
helper writes a generic refusal to stderr on failure, and the launcher may
continue operating after closing its reporting descriptors. The helper never
inherits fd 9. Put these functions in the coordinator launcher itself.

<!-- fleet-role-launcher-begin -->
```bash
pg_role_send() {
    local reply
    [[ -n ${pg_role_tx-} ]] || return 1
    # A closed pipe can signal this short writer without killing the launcher.
    ( printf '%s\n' "$1" >&"$pg_role_tx" ) 9>&- || return 1
    IFS= read -r -t 5 -u "$pg_role_rx" reply && [[ $reply == ok ]]
}

pg_role_close() {
    if [[ -n ${pg_role_tx-} ]]; then
        exec {pg_role_tx}>&-
        unset pg_role_tx
    fi
    if [[ -n ${pg_role_rx-} ]]; then
        exec {pg_role_rx}<&-
        unset pg_role_rx
    fi
}

pg_role_start() {
    local binary=$1 state=$2 run_lock=$3 provider=$4 label=$5 key=$6
    coproc PG_NOW_ROLE {
        exec 9>&-
        exec "$binary" fleet-role-register --state "$state" --run-lock "$run_lock" \
            --provider "$provider" --public-label "$label"
    }
    local source_rx=${PG_NOW_ROLE[0]-} source_tx=${PG_NOW_ROLE[1]-}
    pg_role_child=${PG_NOW_ROLE_PID-}
    [[ -n $source_rx && -n $source_tx ]] || return 1
    # Duplicate these two descriptors so the short writer can use them in a subshell.
    exec {pg_role_rx}<&"$source_rx" {pg_role_tx}>&"$source_tx" || return 1
    exec {source_rx}<&- {source_tx}>&-
    pg_role_send "$key" || { pg_role_close; return 1; }
}

pg_role_without_fds() (
    pg_role_close
    exec 9>&-
    "$@"
)
```

Call `pg_role_start "$pg_spawnd" "$spawner_state" "$run_lock" "$provider"
"$public_label" "$stable_role_key"` once, from the Bash process that holds fd 9.
Add `pg_role_close` to its existing exit cleanup before releasing fd 9. The
launcher uses the following wrapper around the turn worker and each blocking
sleep or event wait, so they inherit neither the lock nor the reporting pipe.

Send `turn` immediately before entering the synchronous turn worker. Send
`event_wait` immediately before entering a confirmed event wait or its sleep.
Send `unknown` on a worker or wait failure. Each send uses
`pg_role_send ACTIVITY || pg_role_close` and leaves existing loop and failure
handling in place. For a turn worker or wait implemented as a shell function
whose mutations the launcher needs, apply the descriptor closures at that
function's child command boundaries instead of moving the function into a
subshell.

The synthetic CLI tests execute the Bash adapter and Rust producer, collect with
`agents-view --local --write --json`, and read the masked publication with
`agents-view --publish`. The deployed four-host comparison remains separate
acceptance evidence.

## Privacy

A row holds program, model, item key, start, the last name of the folder, and a name. A command line is read and never copied: model and item key pass a fixed shape. The shared account-name rule applies at every folder depth. A process folder immediately under an account directory can be someone's home, so the process row omits its name. A session name is taken only when a person or a peer gave it, or when it is derived from a folder that may be named. The item comes from a key in the arguments or in a brief that is the standard input, else from the branch.

## Tests

`fleet_role_registration.rs` compares the local inventory with the published roster before and after the two launchers exchange running and event-wait states. Each provider keeps its identity. The masked label stays out of both views.

`agent_view_processes_tests.rs` on a made process tree through `agent_view_inventory.rs::local`: one row per agent for claude, codex, opencode, gemini with and without a record; helpers and servers give no row; a secret in an argument is not published. `ui/tests/now.spec.ts`: the hand-started row and the count of places taken by hand. All fail on the base.

`agent_view_job_tests.rs` covers matching from the roster and the job record, a reused PID, two workers of a shared session, a finished job with a live worker, and collection with an absent roster or a failed or partial scan. The process tests simulate PID reuse during the command-line and environment reads. The job ordering tests reverse the input order and check row ownership and relationships.

## Non-goals

Processes of agents on computers the collector does not reach; stopping or steering them.

## Acceptance

One row per agent for each program, with and without a record; helper processes and servers are no agents; no argument text leaves the computer; a process table that cannot be read in time fails only its own part, named with the reason.

Written by the implementer before the code; no separate design review ran.
