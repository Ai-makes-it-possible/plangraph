# Oversight inbox

The `pg-oversight.timer` user unit runs `plangraph oversight run --due` each
minute. The host's role determines which checks run. Each check follows its cadence in
`checks.toml` and `checks-keeper.toml` under `rust/plangraph-cli/src/oversight/`. The runner updates
`heartbeat.json` and appends check results to `runs.jsonl` under
`~/.local/state/plangraph/oversight/`.
The user service allows up to 180 seconds for each invocation. The oversight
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
Urgent transitions notify the site overseer. The runner journals new, changed and ended
findings and one unchanged count using its last saved snapshot. Acknowledging a finding
leaves it open in the journal until the condition clears.
The shipped schedule leaves out the two checks that read alpha, while feeder idle-capacity
findings still run.

## Sessions waiting

`sessions.waiting` runs on the keeper host every ten minutes and reports to the overseer as
urgent. A project stands still when it has ready items (ready or held in the Keeper) and no
writer has run for 60 minutes. A closed item, a push, a commit, a Keeper state change or a
state line such as "waiting for ..." does not excuse it. The newest run, commit or state change
is named only as the last activity. The clock starts at the first reading without a writer and
is kept in the check's data, so the report comes 60 to 70 minutes after that reading.

There is one finding per project, with the number of ready items, since when no writer runs and
the last activity. It is sent again every hour while it lasts and clears when a writer runs, no
item is ready or the project is paused. A project that has a writer is not judged further.
Repositories and pauses come from [`[projects.NAME]`](../site-config.md#schema); a project
with ready items that the table does not name is reported as not configured.

Every computer of the host table answers `plangraph oversight writers` with one JSON line. A
writer is a running spawner or launcher writer run, or a `claude`, `codex`, `opencode` or `agy`
program of the same user whose working folder is inside a writer clone; the clone's `origin`
names its repository. Clones are the folders directly under `PLANGRAPH_HAND_WRITER_ROOTS`, read
from the environment or `~/.config/plangraph/hand-writer-reaper.env`. A computer without roots
shows no hand-started writer, and the finding notes it. An attended or coordinating session is
no writer. Agent programs are read from `/proc`, so the census of a computer that is not Linux
fails. So does one with a writer run that names no project and whose folder has no readable
`origin`. The commit times of the clones share eight seconds; the note counts those not read.

The Keeper is read while the computers answer, each of its two reads within ten seconds.
A computer, a state file, the Keeper or a session list that cannot be read makes the run blind
and is named. A project is not called idle from missing data, and its clock goes on. A second
failed reading in a row is a finding of its own, sent hourly, that lists the projects waiting
for it. A computer whose release has no `writers` verb counts as unreadable.

### Questions for the overseer

The check reads the files named by `sessions_waiting.state_files`. A question is one list line
under a `For the overseer` heading that ends with `?`, starts with `Q-` or holds `| default `.
It may start with its time as `YYYY-MM-DDTHH:MMZ`; without one, its age counts from the first
reading that saw it. It is answered by `ANSWER:` on the line or on an indented line below it:

```markdown
## For the overseer

- 2026-01-05T09:00Z Q-7 which order for the two releases? | default oldest first
  ANSWER: oldest first
```

A question that is unanswered for an hour is reported with its file and line. With no state file
configured the check stays blind and names that.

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

`units.service-failed` reads manifest units every five minutes and alarms at the start of a
failure and daily while it lasts. It shows the systemd result, exit status or signal, and the
last error found in a bounded journal tail for that invocation. The journal line is redacted
and capped at 120 characters. A unit with no invocation can still report its systemd result.
When an invocation has an unreadable journal, the message names that gap and can be
followed by the full cause once it becomes readable.

## Alarm delivery

The logical inbox role is `overseer`. The default schedule and the router liveness watchdog
use the role from `[oversight] overseer_role` in the [site config](../site-config.md).
`fleet-name` resolves that role afresh to its current session. Without a session, a single
`oversight.blind:alarm-target` finding names the gap and its urgent lines stay due.
The configured role's bus route supplies a temporary alias for the resolved session.
An existing session alias on a different route is a delivery gap.

The sender takes a delivery lock, groups waiting lines by cause and sends one message per
cause. A grouped message shows the count and oldest and newest waiting times. A recent
single finding includes its detail. Lines older than a day contribute only to the count.
A numeric bus receipt covers the lines in its message. An acknowledged or cleared finding
is removed from the work to send. A due finding that recovers can stay open for up to a day
with its summary prefixed by `recovered:`.

The client gets a private, empty spool for each attempt. The inbox owns urgent retries,
including when the client only queues a line or times out. Legacy copies recorded by
oversight are removed before delivery resumes. Other clients' queued messages keep their
original IDs and are drained with the remaining pass time.

`[paths] fleet_msg` can select the client. The defaults are the registered checkout's
`tools/fleet-msg` and then the configured checkout's. A missing or unstartable client leaves
one `oversight.blind:client` finding and the urgent lines stay due. `plangraph setup check`
names the affected host and exercises the installed wrapper with a local help request.
The router watchdog records its event with `plangraph oversight router-alert MESSAGE` before
it tries to send the alarm.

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

Each keeper read has its own limit of 8 seconds and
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
day or more ago. The disk pressure sampler writes a notice when it completes so
the check can see a successful run under that unit's journal ceiling.
A run that exits 0 counts as failed when a line of it reports an
error or a refusal (`ALERT`, `ERROR`, `error:`, `BLOCKED`, `REFUSED`, or a JSON
line with `error`, a refusing `decision` or `status`, or `alarm` with no freed
byte). A cause is made of systemd's or the run record's result word and exit
number, or of fixed words such as `reported an error`: no finding or incident
repeats a line that a service or a run printed, or a recorded reason. Dry runs and the feeder's routine refusals do not count as failures. A
service whose timer is off, or that is inactive and not enabled, opens nothing.
Each group is one finding for `overseer`. When an open item declares
`Friction-Signature:` for the cause, for the recorded reason of its runs (matched only, never
repeated) or for `failed systemd unit NAME`, that item
gets one incident, and one more when a run succeeds and the group ends. The check
never defines an item. An unreadable record or journal is reported as unreadable. The
system journal answers with nothing to a user without access, so this check and the
kills of `host.memory` first ask for the entry of the first process.

`timer.noisy` reports a warning that a cleanly exiting service repeats. The Keeper
writes every line at info priority, so for `plangraph-keeper.service` the check
reads all lines of the last hour and reports each distinct error, however often, with
its text and count: a Traceback by its exception line, a logger line, and a line
of its own that names a failure. Timing, lock, snapshot build, `client_hangup`,
named close record and release receipt count lines are left out, as are a
`failed=0` count and a recovered snapshot build.

`disk.refusals` alarms when three or more native writers ended with `disk_low`
within an hour although a fresh reading of the named filesystem shows more than
20 GB free.

`disk.used` alarms the site overseer once while the root filesystem is
above 85% used, naming the five largest directories that `pg-disk-hygiene`
measured on it.

`install.current` warns when an installed program differs from the release receipt
of this host, or the receipt's Rust source differs from the checkout's
`origin/main`.

`keeper.health` reads the Keeper each minute and alarms on the second read in a
row that gets no answer.

`keeper.fleet-projection` reads the Keeper host's published snapshot at the
site's `paths.keeper_snapshot`. A `fleet_error` of `projection_failed` opens
one finding and records the snapshot name and generation time. Each subsequent
failed snapshot updates that finding. The first readable snapshot without the
marker clears it. The snapshot read is bounded at 256 MiB. An unreadable snapshot
produces an `oversight.blind` finding.
The Keeper journal remains the fallback when the snapshot is unreadable or a
projection warning is newer than the last healthy snapshot. Other journal
findings use their existing rules.

A runner that no longer starts cannot report itself. `oversight.keeper-runner`
runs on the worker and WSL hosts, reads the heartbeat of every registry host
whose `env.PG_HOST_ROLES` names `keeper`, and alarms the site overseer
after two stale or unreadable samples, then daily. A keeper without a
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
