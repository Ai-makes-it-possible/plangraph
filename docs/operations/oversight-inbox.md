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

`units.service-failed` runs on every host every five minutes. It takes its
units from `deploy/manifest.toml` and, for each one systemd holds as failed,
sends `attended-impl` one urgent line with systemd's result word and the exit status
or signal number for it, never a line that the unit printed: when the
failure starts and once a day while it lasts, until the finding is
acknowledged. A manifest entry's `owner` names the role that answers for it;
every owner must be a recipient of this check.

The check also covers failed sockets. When systemd does not answer in time, the
line says `cause not read` and the result follows once it can be read. The
inventories of the two managers run beside each other, as do the unit reads,
each unit with its own limit of 8 seconds. A result that has gone out keeps its
daily rhythm when a later read fails. The time of the last line is part
of the finding's record: a unit that fails again after its finding closed starts
fresh.

Every urgent line, one-time alerts and reminders alike, counts as sent only once
`fleet-msg` reports it `sent` with a sequence number. Until then it is due: every
sending run sends what is due, so a `queued` line or a failed or interrupted run
sends it again, and a line can arrive more than once. A finding whose line is due
stays open for up to 24 hours after its condition ended, and its summary then
starts with `recovered:`. The delivery has a lock of its own: a run that finds it
taken sends nothing. A receipt that cannot be written is filed as
`oversight.blind:delivery` and the other recipients are still served. No command
ends later than 75 seconds after the run started, inside the unit's 90; each
recipient gets at most 8 seconds and no more than its share of what is left.

The client writes each line into `oversight/` inside the shared spool, so that
older queued messages do not delay it; a line that is only queued moves to the
shared spool, as does what an earlier run left in `oversight/`. After the last
recipient each queued message is sent again under its own id with the time that
is left, and removed on its receipt. The backlog check counts both folders. A link in place of `oversight/`
is not followed: nothing behind it is moved or deleted, and no line is sent.

On the keeper host `keeper.waiting` reports:

- the Keeper's stalled, merged-open and projector alarms;
- open questions past their deadline, one line per question;
- operator items in the inbox for over three days;
- operator steps without probe evidence, without their wrong-host guard, or
  holding a priority 9 item for a day without a keeper event;
- work on a gate or goal path with all dependencies done and unclaimed for two
  hours;
- `origin/lane/` branches ahead of `origin/main` and idle for a day;
- a projector watermark that is missing or older than 30 minutes;
- a Claude burn index above 1.0 for the day.

Cancelled items are ignored. Each keeper read has its own limit of 8 seconds and
runs beside the others; a read that fails leaves the findings of the other reads
in the inbox. Each git command of the lane scan has a limit of 3 seconds inside a
scan of 12; a lane that runs into it is `not checked` and the scan goes on. The
finding line holds counts only: the items not checked, the reads that failed by
their fixed names and the lanes skipped. It names no item or lane, so nothing in
it is cut or redacted. The run's record in `runs.jsonl` and a `NOT-CHECKED` journal
line hold every item and lane with its own reason under `not_checked`. Alarms and overdue questions enter the inbox before item and lane findings. An open step, gate or goal item or lane item is called idle only when
the Keeper's view of the item shows no event in that time. An item whose view is
not read, or carries no readable `last_activity`, and every such item while the
open questions cannot be read, is `not checked`. A stored
`watermark_stale` alarm is reported only while the watermark cannot be read.

`checks.always-failing` runs on every host every hour. It reads the journal of
the services in `deploy/manifest.toml`, the spawner's run records (by role and by
route) and the feeder's events of the last 30 hours. A group opens when every run
of the last 24 hours failed, there were at least four, and the failures began a
day or more ago. A run that exits 0 counts as failed when a line of it reports an
error or a refusal (`ALERT`, `ERROR`, `error:`, `BLOCKED`, `REFUSED`, or a JSON
line with `error`, a refusing `decision` or `status`, or `alarm` with no freed
byte). A cause is made of systemd's or the run record's result word and exit
number, or of fixed words such as `reported an error`: no finding or incident
repeats a line that a service or a run printed, or a recorded reason. Dry runs and the feeder's routine refusals do not count as failures. A
service whose timer is off, or that is inactive and not enabled, opens nothing.
Each group is one finding for `attended-impl`. When an open item declares
`Friction-Signature:` for the cause, for the recorded reason of its runs (matched only, never
repeated) or for `failed systemd unit NAME`, that item
gets one incident, and one more when a run succeeds and the group ends. The check
never defines an item. An unreadable record or journal is reported as unreadable.

`disk.refusals` alarms when three or more native writers ended with `disk_low`
within an hour although a fresh reading of the named filesystem shows more than
20 GB free.

`disk.used` alarms `orchestrator` and `overseer` once while the root filesystem is
above 85% used, naming the five largest directories that `pg-disk-hygiene`
measured on it.

`install.current` warns when an installed program differs from the release receipt
of this host, or the receipt's Rust source differs from the checkout's
`origin/main`.

`keeper.health` reads the Keeper each minute and alarms on the second read in a
row that gets no answer.

`keeper.routes` reads the Keeper each hour and alarms `overseer` when it lacks a
route of `origin/main`: it then runs an older program than the code that calls it.
The check asks with no token and reads main's route tables with
`git ls-remote` and `git show` in `PG_REPO`, without a fetch. The tables are the
Python route sets and `keeper_deploy/native_routes.txt`, the routes the native
service always adds; routes that a setting turns on are not compared. A main that
the checkout has not fetched, a table it cannot read and an answer that settles
nothing leave the check blind (`oversight.blind`). A Keeper with both methods for
one verb records one refused request per method and run.

A runner that no longer starts cannot report itself. `oversight.keeper-runner`
runs on the worker and WSL hosts, reads the heartbeat of every registry host
whose `env.PG_HOST_ROLES` names `keeper`, and alarms `attended-impl` and
`routing` after two stale or unreadable samples, then daily. A keeper without a
route counts as unreadable, and so does a reply whose runner line names another
host than the asked one, by registry id or alias. A host names itself in that line
by `PLANGRAPH_HOST_NAME` when that is a valid name, else by the canonical id of
the `self` entry of its `hosts.json`, else by the label of its last run, or of the
command when it has none. The same rule holds for `--hosts all` and `collect`. The query names a role that receives nothing, so the
answer does not grow with the inboxes.

The Keeper liveness check reads `GET /v1/health`. The endpoint publishes
`status` and may supply `claim_preflight_s` for claim clients. A successful
`status: ok` clears the reachability streak. When the response supplies an
applied `schema_version`, the check compares it with the schema compiled
into the CLI.
