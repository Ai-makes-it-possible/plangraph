# Session lifecycle: stop, reap and resume

`pg-session-resume` (rust/pg-session-resume) closes agent sessions by code and records
how to resume each one. Review producers publish findings for a specific lane and
reviewed head. The tick resumes the original writer when it can verify a pending round.

## Launch record

`<state>/launch/sessions/<session_name>.json` (state = `$ROUTING_STATE_DIR`, default
`~/.local/state/routing`). The launcher owns the initial fields. The tool keeps unknown fields
and publishes each stop and acknowledged resume in one atomic rename. It reads `cwd`, `ts`,
`name`, `session_name`, `lane` (else the last component of `cwd`), `agent` (`claude` default,
`codex`, `opencode`) and the handle: `session_id` (Claude; the job id is `job_id`),
`thread_id` (Codex), `opencode_session` (OpenCode).

`fleet-launch` passes dash-prefixed briefs as positional text. A launch without
a resolved Claude session exits with `FAILED no session` and reports the
startup detail when Claude provides one. When targeting another host, the
caller reads the brief before launch. For a fresh launch preview the destination
stages the brief and MCP configuration in private temporary files and removes
them when the preview exits. A numbered resume preview receives its brief on stdin.

The lane status file `$PG_PR_DIR/<lane>.status` (default `~/.local/state/pr`) is the
batch-writer STATUS_FILE: a line `<lane> DONE` and a line `HEAD: <40 hex>`. The last `HEAD`
line decides; a malformed one clears an earlier valid one.

## Findings delivery

`pg-session-resume deliver --lane LANE --head HEAD --findings FILE [--pr-dir DIR]`
prints the allocated round after publication. The latest lane status HEAD must equal
the supplied 40-digit lowercase SHA. Lane names have 1–128 ASCII characters, begin
with an alphanumeric character and may also contain hyphens and underscores.

| File in the lane status directory | Contents |
| --- | --- |
| `<lane>.findings.<round>.head` | The reviewed SHA followed by one LF. |
| `<lane>.findings.<round>.txt` | The original UTF-8 prompt, 1–65,536 bytes, with no NUL. |
| `<lane>.findings.lock` | The stable lock for allocation, publication and idle reaping. |

Rounds use ten decimal digits, starting at `0000000001`. Either file reserves its
number. Both files are immutable. The producer syncs each private temporary file before
renaming it and syncs the directory after publishing each file. The head is durable
before the prompt is visible. After an uncertain publication error, check the numbered
pair before retrying. A definite `findings-lock-busy` means no round was reserved.

The reaper takes the same lane lock without waiting and holds it through the stop and
its record updates. A complete valid pair for the current status head above
`resume.round` keeps the session alive. An invalid lane, busy lock or unreadable lock
defers the stop with a named reason. A stale or invalid pair supplies no pending round.

## Resume launch wrapper

`pg-session-resume launch --claim ID` runs a previously saved claim in its
canonical worktree with `PG_RESUME_CLAIM=ID`. The supervisor starts the wrapper
in its own process group. The wrapper holds the stable
`<state>/launch/resume-claims/<claim>.lock` until it records the child exit.

The wrapper syncs its PID and start time in the claim's private JSON sidecar
before starting the agent. It records that dispatch is about to begin before
exec. The agent receives the original session handle and validated findings as
separate arguments. Claude retains saved model, effort, permission mode, MCP,
settings, denied tools and appended system prompt. Legacy records use the fleet
permission mode and role's tool restrictions when those fields are absent. The
system prompt is appended when the launch record contains its text. Codex
retains saved model, effort, sandbox and approval policy.
A Codex record with Claude-specific settings is refused as
`unsupported-resume-settings`. A successful exec records
the child PID and start time and the exact prompt used. If the agent exits
quickly, the sidecar keeps that identity and the exit status. While a process
is live, adoption checks that identity against procfs, along with the claim
environment and working directory. The wrapper refuses a second invocation
for the same claim even after releasing the lock.

## Resume on findings

`tick` reconciles saved claims and considers the earliest eligible round for the
newest launch in a stopped lane, even when a predecessor stopped later. A live
record, pending stop or unresolved claim defers new admission for the lane and
logs its cause for the first waiting round without an active claim. Admission
and findings reaper diagnostics leave the launch record untouched. The stop
snapshot, reviewed sidecar, lane status
and checkout HEAD must agree. The wrapper rechecks the original worktree's
identity and cleanliness before exec. Unreadable launch records defer admission
and log once until the next successful scan of the launch directory.
A claim stays on its original host. `--resume-min-available-mib` sets the minimum
available RAM (default 2048 MiB). Each successful wrapper spawn reserves one
floor's worth of memory in the current tick while its usage may be catching up.
Unknown or insufficient RAM leaves the round pending and logs
`ram-insufficient` without reserving an attempt.

Claude and Codex acknowledge with a complete user message in the same transcript
after the claimed offset. Its joined text must equal the prompt byte for byte.
OpenCode acknowledges with the wrapper's positive exec receipt for that claim.
After 60 seconds without a receipt, the tick logs `resume-receipt-pending` for
an ambiguous claim and continues watching it. Each distinct receipt diagnostic
is recorded once per claim. After 60 seconds from admission,
the tick can retire an unpublished owner or a wrapper that recorded it had not
started dispatch. The tick takes the same claim lock and rereads the sidecar
before recording failure, so a delayed wrapper cannot start the retired claim.
Legacy claims without an admission time start that grace on their first tick
without a positive exec. A definite no-delivery failure can retry after 60
seconds. Three failed attempts exhaust that round and leave later matching
rounds eligible.

Acknowledgement advances the round in the launch record and updates
`<lane>.resume.json` to `running`. The marker carries the lane, host, handle,
session name, launch timestamp and run ID, round, last stop time and transition
sequence. A later tick repairs a stale marker from the canonical record and
upgrades legacy markers that match the launch timestamp, session name and handle.
The record retains each settled receipt for verification against its original
findings. A new stop uses a later sequence, even in the same second. A DONE
status from before the resume is stale. A live Codex or OpenCode child needs
fresh activity and a fresh turn-end marker for idle reaping. After a Claude
resume, the supervisor retries a missing job lookup in the daemon roster.
The launch child can exit before the daemon worker, so without a usable job
state, recording Claude stopped also needs a fresh roster confirming there is
no live worker for the handle.

## Stop

A stop needs the runtime's own positive idle signal:

- Claude: `~/.claude/jobs/<job id>/state.json` says `state: done` with no running tasks
  (`working`, `blocked` and a job with tasks are kept; `stopped` only gets its record
  written; an unreadable state keeps the session and logs once). The count is `inFlight`
  tasks + queued + drainableMonitors; a count that is missing or not a number is
  `job-tasks-unknown`, never zero. Activity is the newest of the transcript and state.json mtimes.
- Codex and OpenCode: `pid` and `pid_start` (field 22 of `/proc/<pid>/stat`; a pid with
  another start time is never signalled, a process confirmed gone counts as already stopped,
  an unreadable `/proc` entry keeps the session as `no-runtime-state`), no child
  process, and `turn_end_path`, a file the runtime or launcher touches when a turn ends: its
  mtime must be strictly newer than the activity (nanosecond mtimes; the same instant or the
  same second proves nothing). Without it the session is kept (`no-idle-signal`). Activity is
  `activity_path` (a per-session file the launcher names), else the Codex rollout file;
  OpenCode without `activity_path` is never reaped as idle.

Codex/OpenCode are stopped with SIGTERM through a pidfd opened for the recorded pid and
re-checked against `pid_start`, so a reused pid is never hit, and `stopped` is published only
after the whole process is confirmed gone through the pidfd (10 s; a survivor logs `stop-failed`
and the record stays unmarked). A zombie leader whose other threads still run is a running
process, not a gone one: a zombie leader counts as gone only when the kernel reports through
the pidfd that every thread has exited, never from a scan of `/proc`.
This process inspection and termination require Linux. Other hosts report the process
identity as unknown and keep the session.

A kept session logs its reason once per cause (`stop_refused` in the record, set only after the
log line was appended, so a failed append is retried by the next tick): `no-job-state`,
`job-<state>`, `job-has-tasks`, `job-tasks-unknown`, `no-process-identity`, `no-idle-signal`,
`turn-open`, `has-children`, `no-runtime-state`, `no-resume-handle`. Never stopped: a session
without a handle, and names matching (case-insensitively) the built-in globs `*-L1`, `*-L1-*`,
`L1`, `L1-*`, `routing*`, `plan-*`, `overseer*`, `*planner*`, `*judge*`, `plangraph-oversight*`
(a superset of the Python reaper's list) or a line of `<state>/launch/stop-allowlist.txt`.

A stop writes `state: "stopped"`, `stopped_ts` and `resume: {agent, handle, head (git HEAD at
the stop), worktree (inode and git dir), status_head, round, stopped_ts, reason}`; head and
worktree stay null when their lookup failed. `resume.handle` is the "resumable" mark; the lane
gets `<lane>.resume.json` with the same handle. A stop belongs to the launch that produced it (`resume.launch_ts`, `launch_run`, `handle`
must equal the record's `ts`, `run_id` and handle), so a `fleet-launch --respawn` copy of the
record is a live session again. Before a session is touched, the snapshot of the stop (head, worktree, status head, round,
reason, time) is written to `<record>.pending` next to the record (owner-only, 0600, as the
record and the lane copy are). The clock and then the runtime are checked again right before the
signal (a turn or child that started, or activity that moved, keeps the session). One function
(`drive`) owns the stop from there, in this order, each step idempotent and repeated by the next
tick for as long as the sidecar exists: the sidecar says `attempt`; the stop command succeeds
(`stopped`); the record holds the stop (`state`, `stopped_ts`, `resume`, one atomic rename); the
lane copy; the stop line in the log, once. The log matches whole fields
`handle=<id> stopped_ts=<ts> launch_ts=<ts>` and includes `sequence=<n>` for new stops, so two
stops separated by a resume in the same second each get a log line. The sidecar advances to
`logged` and is removed. A launch whose sidecar is unresolved
gets no fresh stop. An `attempt` is ambiguous (the stop may have succeeded before the write that
would say so failed): when the record already holds it, or the runtime shows the session
stopped, it is a stop (`resume.unconfirmed: true` in the second case); when the session still
runs it is removed; when the runtime cannot be read it is kept and reported
(`event=stop-unconfirmed`). A sidecar whose phase is none of the three (`attempt`, `stopped`, `logged`), or has none, is
`unknown`: it is kept as it is, the launch stays live and gets no fresh stop, and it is reported
once (`why=unknown-phase`, one marker whether or not the runtime can be read); only the runtime
showing the session stopped publishes it. A `logged` sidecar of a record that does not hold the stop is removed. A sidecar that cannot be removed is reported (exit 2). All /proc reads
go through one root. New-format lane markers follow launch order, then use the
lifecycle sequence within a launch. Stopped markers retain the original
stop-time ordering when comparing against a different legacy launch. A running
receipt can replace a legacy marker with an earlier launch time. A kernel lock (flock on
`<state>/launch/pg-session-resume.lock`) keeps two ticks apart: a second one prints that the
lock is held and leaves the work to the first. An unusable lock path exits
with `tick-lock-io`.

Commands:

- `stop-done`: stop a live session whose lane status says DONE with a valid `HEAD`, quiet for
  `--quiet-s` (60); `--session <id>` restricts it to one session, `--delay-s` waits first.
- `reap`: stop a live session idle for `--idle-min` (30). `python -m plangraph.session_reap`
  stays the reaper for Claude jobs without a record.
- `tick`: settle stops, reap idle sessions, then reconcile and admit resume claims.
- `stop-hook`: the Claude Stop hook; reads the hook JSON on stdin and starts a detached
  `stop-done --session <id> --quiet-s 0 --delay-s 3`.

Wiring (not enabled by this change): `deploy/systemd/pg-session-resume.{service,timer}` run
`tick` every minute; enabling a timer or registering the Stop hook needs a routing D-id.

## Log

One line per event, appended to `<state>/session-lifecycle.log`:
`ts=<unix> event=stop|stop-skipped|stop-failed name=<session_name> age_s=<since launch>
reason=done|idle ram_freed_mb=<MemAvailable delta or unknown> handle=<id>` (`stop-skipped` and
`stop-failed` carry `why=` or `error=` instead of the last fields). A line that cannot be
appended makes the run exit 2.

Ready and boot relaunches run `plangraph oversight handoff-check --session ID --role ROLE`
before claiming the handoff. The check refuses unresolved friction belonging to the
outgoing session or role and warns about foreign or unattributed friction. A refusal
leaves the session and its retry eligibility intact.

The context guard's `ready` step also runs `plangraph handoff-form check <handoff>`
(`rust/plangraph-cli/src/handoff_form.rs`): exit 1 prints one reason per line and refuses
ready; a missing `plangraph` or one that does not know the command (exit 2) skips the check.
Run `plangraph handoff-form template` to print a valid starting handoff. Replace its sample
title and fill the applicable sections before marking the handoff ready.
The checker treats a code fence in a list item as a code block when reading headings.

## Controller startup and shutdown

`pg-fleet-lifecycle.service` runs `pg-spawnd session-lifecycle boot-resume` after
`claude-daemon.service` and `network-online.target`. The unit stays active after a
successful recovery pass. Stopping the daemon stops the lifecycle unit first,
so `pre-shutdown` can collect the required roles' handoffs while the daemon is
available. The Rust recovery path leaves live roles in place and records each
boot recovery attempt before it launches a replacement.

On the controller, install the lifecycle unit beside the daemon's user unit.
The installed `pg-spawnd` needs the router ops directory, including
`required-roles.json`. On Linux, `plangraph host-sync --data-dir DATA --bin-dir BIN`
links `DATA/router/ops` beside the user `bin` directory when the data checkout contains
the required-role list. It preserves existing paths and reports a conflicting destination.
A service drop-in can select an ops directory with `PLANGRAPH_FLEET_OPS`.
With user linger enabled, enable the lifecycle unit so the daemon pulls it in at boot.
When using the default role file, the lifecycle command alerts if the ops
directory is unavailable and names the path it tried. `ROUTING_REQUIRED_ROLES`
selects an explicit role file.
After a planned daemon restart, collect the unit journal and compare the
required roles in `claude agents --json` before and after the restart. A failed
recovery pass exits nonzero and records role failures through the lifecycle
alert path.

A failed launcher call includes its argument vector as a JSON array and the
last six nonblank stderr lines in the lifecycle alert. The argument boundaries
are preserved when paths contain spaces.

## Context watchdog pass

`pg-spawnd session-lifecycle context-watchdog` prints what one pass of the context watchdog
decides about the sessions of this computer. It writes and starts nothing without `--apply`;
with `--apply` it raises its alerts and recycles ready sessions, and one pass runs at a time.

The pass reads the sessions of this computer and of every enabled host in the launch policy,
each separately. A host that does not answer within its time limit is unknown: the sessions of
this computer are decided as usual, one alert is written for that host and outage, and the pass
exits 0. A host that answers with something unreadable is treated the same, and alerted at the
third pass; so is an enabled host without an SSH route.
A fault of this computer (its roster, its daemon roster, its policy, a missing router ops
directory, the pass lock, the pass's own records or an SSH that cannot be run) makes the pass
exit 1. The roster counts as unreadable when a row names no session or has neither `status`
nor `state`, or when the daemon roster is there but is not a map of workers that each name a
process.

The daemon starts on demand and removes its roster when it ends. A roster file that is not found,
together with no running `claude daemon run` of the user, proves that there is no background
worker: each background record is reported by itself as ended, and interactive rows count as
before. A missing roster beside a running daemon, or an unreadable process list, proves nothing:
such a record is reported as one that cannot be judged, and only its role waits. Another computer
is asked for the same three facts; without a readable roster or that proof it is unknown.

For a session of this computer the pass:

- judges it on its own launch record and the context caps it was launched with;
- alerts when it is idle for 30 minutes after a hard-cap warning without a ready marker, or
  reached a cap without a launch record;
- leaves attended sessions, deliberately stopped roles, sessions with live children and
  sessions under the handoff cap alone, and reports once a session it skips at the hard cap;
- recycles a session whose ready marker names a handoff, when it has a launch record and its
  role was not stopped on purpose, through the successor step that `ready` runs.

For opted-in [coordinating sessions](spawner-sessions.md#compaction-window-of-a-launched-claude-session),
PostToolUse handles handover timing after compactions or elapsed session age. It writes the
same attendance lease the watchdog reads. The watchdog can alert as soon as that lease
expires if the existing hard-cap warning and the idle transcript meet its alert criteria.
A resume keeps the session age. The ready marker
starts the successor, whose new launch record starts a fresh age and compaction count.

A recycle waits when the role is recorded on an unknown computer, or when a session of the role
that is not older (higher counter, else later start, or named by the launch record) may live
elsewhere. Any other live local peer holds a watchdog successor back. Direct `ready` can leave
an older local peer running after over 30 minutes of transcript inactivity and verified absence
of attendance. At the final check the launcher looks for new transcript copies and changed
job links. When a peer vanishes or changes processes, the original process must have exited.
A replacement also needs a verified process identity and a start time before the ready marker.
If a known successor fails to answer in time, the launcher can retry once. It must first stop
the recorded job, verify that its process exited and no replacement is running, and repeat
the admission checks. If any of those checks fails, the launcher keeps the outgoing session.
Both launch records protect their live owners, including legacy records that
store only a session name. Before each Claude start, the launcher uses private copies of the
verified pair, checks peers again and publishes the restart prompt. It reports idle peers once a
new successor is proven. A handoff is tried three times an hour, then one alert asks for a
relaunch by hand.

The pass decides only about sessions of this computer, so each computer needs its own pass. It
does not check stalled flows or writers or forward messages, and `watch-stalled` stays a
separate step. A role whose session ended without a handoff is left to the
[restart pass](#restart-pass-for-required-roles). The scheduled unit in `deploy/ctx-watchdog`
still calls the earlier script; its owner decides when to switch it.

## Restart pass for required roles

`pg-spawnd session-lifecycle revive` prints what it would do about each role in
`required-roles.json`; with `--apply` it does it, one pass at a time. `pg-fleet-revive.timer`
runs it once a minute and after a boot (setup component
[`fleet-revive`](setup-components.md)). A role whose launch record names another computer is
skipped.

Sessions are read from the running processes: Claude's `sessions/*.json` checked against each
process start time, the job records, and `claude` processes that name a session. A role with a
live session is left alone, however it was started, and its newest conversation is remembered.
A role counts as ended after two looks without a session; a dry run, which saves nothing, shows
the start at once. An ended role is resumed with its own
newest conversation: the remembered one, or that of a launch record with a higher counter, and
only one with at least one answer on disk. The new session gets the launch flags of the old one
and runs in a tmux session and a systemd scope of its own, outside the daemon's.

Nothing is started while the file `off` exists, for a role in `stopped-roles`, within 900 s
after a boot (the terminal restore goes first; set `PG_REVIVE_BOOT_QUIET_S` in
`~/.config/plangraph/fleet-revive.env` to change it), with less than 2000 MB free, while another
launcher holds the role, or while a session record cannot be judged. So after a reboot a role
returns after about 16 minutes. A role gets at most three starts an hour, 180 s apart, then one
alert. A role without a conversation on disk gets one alert and no start. A failed start alerts
with the launcher's error output. An unreadable role list or memory is alerted once. An alert
that cannot be noted in the memory is pushed at most once an hour.

The state directory is `~/.local/state/plangraph-revive` (`REVIVE_STATE`): `off`, `ignore`
(session names not counted), `sessions.json` and `revive.log`.

The pass finds the transcript of a session with `context_usage::newest_transcript`
(`docs/rust-hooks.md`), which the agent inventory uses for its sign of life too.

## Messages the successor must see

`plangraph resume-digest --role <role>` ends with `== Carried messages`: what other sessions sent to
the predecessor, each with sender, time, a message id and the full text (secret-shaped parts
redacted).

A later answer is no proof that a message was handled. So every message since the predecessor's
card is listed, also one that a turn followed, and the line says so: treat it as possibly done and
act so that doing it twice is harmless. The card's time is the earlier of the time in its header and
the file's time; without a card every message is listed. A message from before the card is listed
when no turn took it: it did not reach the input of a turn that began an answer afterwards.

For a ready handover, run the digest command in the startup prompt. It binds
the outgoing session, its verified card and the launcher's transcript root
even when the daemon has a different environment. If the digest shows a
preview, send a brief startup response. Repeat the command until it confirms
exit. After a delayed or manual exit the digest checks the captured process
identity, roster and daemon mapping. Act on orders only after the reread
includes messages that arrived while the outgoing session was still running.

The launch record keeps `predecessor_session_id` and
the matching card together, including when the same numbered writer resumes. A later
handover cannot move the cutoff for the earlier successor.
Without that ID, the digest starts with the newest numbered session of the role older
than the one asking. While that session still runs on this computer (the successor step stops it once the successor
has answered), the digest waits up to 30 seconds so that what reaches it until then is read, and
says so when it did not stop. It does not wait when the asking session is not yet in the launch
records, or the session list or daemon roster cannot be read; run the digest again in that case.
When using session numbers, the digest looks back through up to five predecessors if
the more recent ones never answered. Transcripts are only read. The `enqueue` rows of the transcript are the messages. The
part is limited to 64 KiB, filled from the newest message, and then says how many earlier ones
there are and in which file. When there is no predecessor, or its transcript is not on this
computer, a note says so.

## Restart prompt

One renderer (`session/restart/prompt.rs`) composes every recycled prompt: the lifecycle launches,
the launcher's preamble and this command, which an external watchdog calls instead of composing.

`pg-spawnd session-lifecycle restart-prompt --role ROLE --handoff PATH [--original PATH | --minimal] --output PATH`

The output starts with one `Restart from handoff` line. From the original it drops a BOM, leading
empty lines, every leading restart line (any hint wording) and the Model, Effort and Caps block a
launcher wrote directly below one; everything from the first other line on is kept. A named original
that is missing (`original_missing`) or unreadable (`original_unreadable`) exits 1, `--minimal` with
`--original` exits 2, and the output then keeps its earlier content. A lifecycle launch whose record
names such a `prompt_file` fails instead of starting with an empty body.
