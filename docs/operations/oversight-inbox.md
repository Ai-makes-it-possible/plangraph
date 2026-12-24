# Oversight inbox

The `pg-oversight.timer` user unit runs `plangraph oversight run --due` each
minute. The host's role determines which checks run. Each check follows its cadence in
`rust/plangraph-cli/src/oversight/checks.toml`. The runner updates
`heartbeat.json` and appends check results to `runs.jsonl` under
`~/.local/state/plangraph/oversight/`.
The user service allows up to 90 seconds for each invocation. The oversight
CLI tests launch the Cargo-built binary in a temporary home with an isolated
environment.

Oversight resolves deploy roles from `PG_HOST_ROLES`, then `host-roles`, then
the local entry in `hosts.json`. Both files are under
`${XDG_CONFIG_HOME:-$HOME/.config}/plangraph`, which also supplies the remote
inventory. A malformed registry or invalid role found during role resolution
refuses the run before updating its heartbeat.

The service uses the standard checkout under `~/code/plangraph` for Git-backed
checks. Set the service working directory for installations with another
checkout location.

Run `plangraph oversight inbox --role overseer --hosts all --actionable`
at the start of the oversight beat. The command reports an unreachable
runner as stale and keeps its last available findings. Omit `--hosts all`
for the local inbox. Run `plangraph oversight collect` to refresh the
overseer's remote snapshots without displaying the findings.
WSL entries use the registered distribution and guest PATH for both collection
and acknowledgement. A fresh report remains visible if its cache cannot be
written. On a cache miss the acknowledgement command looks up the finding
in the live inboxes.

Use `plangraph oversight ack ID --item KEY` to link a finding to the item
tracking its fix. An acknowledged finding leaves the actionable view.
The full inbox retains it and continues to record whether the signal
persists or recovers. After recovery, use
`plangraph oversight ack ID --fix SHA` to record the fix commit.

To inspect one signal, run `plangraph oversight run --check ID`.
Urgent transitions notify the configured recipient roles through
`fleet-msg`. Delivery failures appear in the runner journal and the
finding remains readable from the inbox.

## Why a computer is loaded

The scheduled oversight run reads load counters from every work host of the registry each five
minutes and keeps them per host. On each host `pg-spawnd host-load` prints one reading as JSON.
It uses counters every user may read: the kernel's count of created tasks, the CPU time of all
processors and of each process, and the restart count its service managers keep for the
configured units. Of a process it keeps the CPU time, the start time, its number and the group
its short name falls into (`build`, `agent`, `python`, `shell`, `ssh`, `git`, `system`,
`other`). It reads no command lines, environments or file names, and switches on no auditing.

Restarts are read and reported only for the units named in `host-load.toml` in the plangraph
config folder of that host. Without the file no unit is asked about.

```toml
version = 1
systemd_user_units = ["example.service"]
systemd_system_units = []
```

Names are exact: a pattern, a repeated name or an unknown key makes the restart counts of that
host unavailable.

`plangraph oversight run --check host.load` is a diagnostic. It compares a fresh reading with the
scheduled baseline, prints a `HOST-LOAD` line and changes no stored reading, schedule or finding.

The view holds, for each host, the tasks started per second, the processors each group kept
busy, the units that restarted and how often, and the number of restarting units.
`unattributed` is CPU time that no listed process accounts for, mostly work that started and
ended between two readings. `cpu_partial` marks a host whose processor figures do not cover all
CPU use, with the reason: a process row could not be read, `/proc` hides the processes of other
users, or the total CPU counter could not be read or went back. Without that total there is no
`unattributed` figure. A measure that could not be read is listed under `unavailable` with the
reason. A first reading, a reboot and a counter that went back make a measure unavailable for
that interval; they never show as a spike.

Two findings exist. `host.load:<host>:churn` opens when a host starts 20 tasks a second or more
in two readings running. `host.load:<host>:restarts:<scope>/<unit>` opens when a unit restarted
at least three times in each of two readings. A missed reading, or one more than ten minutes
after the last, starts the count again. A host that does not answer, or whose spawner does not
know the command yet, makes the check blind for that pass and clears no finding. A finding
clears only on a pass in which every host answered and every open finding was measured.

## Feeder shadow

On each attended pass, read `plangraph oversight run --check feeder.shadow`
and `plangraph oversight inbox --hosts all`. The comparison reports recent
failed evaluations, missing hosts, idle places, and feeder writers without a
permitted start.
The all-host view reads latest comparison evidence for local and remote
scheduled hosts even when the inbox has no findings. Missing or stale
comparisons are shown for each scheduled host. A live feeder-origin writer whose
status file is neither on a start row of `feeder/starts.jsonl` nor kept in
`feeder/permitted-starts.txt` raises an urgent
finding even if it started before the comparison window. A
`pg-feeder.timer` that has been active for ten minutes without a shadow record in
the last ten is its own finding, for example after a local override drops
`--record-shadow`. While the timer's state cannot be read, or it has only just
started, that finding neither opens nor clears; the same holds while the shadow
history cannot be read. A start record that cannot be
read is a coverage gap: it raises no live feeder alarm and lists no live feeder
run, and placements are still compared. A launch that the spawner still holds in
its queue (`queued`, `queue_claimed` or `planned`) is not compared.
The coverage gap, placement disagreement, live feeder alarm and missing record
have independent keys so each can clear on its own evidence. A healthy comparison
does not open a finding. For machine collection on one host, use
`plangraph oversight inbox --json --coverage`. An available checkpoint follows
the findings array as a `FEEDER-SHADOW` line.

`bus.unanswered` tracks individual and grouped asks until Keeper records an
acknowledgement or a linked reply reaches the sender. For signed replies the
check resolves role names through the fleet bus inventory when configured.
An unavailable forge comparison keeps the ready-head observation incomplete.
Confirmed observations of other heads remain available.

Run `plangraph oversight baseline --accept` to accept the current failed
system and user units on this host. The command replaces the stored
baseline after both managers answer successfully. New failures outside
that baseline produce `units.failed` findings.

The Keeper liveness check reads `GET /v1/health`. The endpoint publishes
`status` and may supply `claim_preflight_s` for claim clients. A successful
`status: ok` clears the reachability streak. When the response supplies an
applied `schema_version`, the check compares it with the schema compiled
into the CLI.
