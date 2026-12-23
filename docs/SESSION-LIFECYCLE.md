# Session lifecycle: stop at DONE, reap idle

`pg-session-resume` (rust/pg-session-resume) closes agent sessions by code and records
how to resume each one. Nobody types `claude stop`. Later slices of SESSION-AUTO-CLOSE add
the findings contract, the delivery of findings and the resume itself; this page holds what
exists.

## Launch record

`<state>/launch/sessions/<session_name>.json` (state = `$ROUTING_STATE_DIR`, default
`~/.local/state/routing`). The launcher owns the launch fields; the tool keeps every unknown
field and writes only the stop fields below, in one atomic rename. It reads `cwd`, `ts`,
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
lane copy; the stop line in the log, once (the line carries the stop's identity,
`handle=<id> stopped_ts=<ts> launch_ts=<ts>`, matched as whole fields, and one already in the log
is not written again); `logged`; the sidecar is removed. A launch whose sidecar is unresolved
gets no fresh stop. An `attempt` is ambiguous (the stop may have succeeded before the write that
would say so failed): when the record already holds it, or the runtime shows the session
stopped, it is a stop (`resume.unconfirmed: true` in the second case); when the session still
runs it is removed; when the runtime cannot be read it is kept and reported
(`event=stop-unconfirmed`). A sidecar whose phase is none of the three (`attempt`, `stopped`, `logged`), or has none, is
`unknown`: it is kept as it is, the launch stays live and gets no fresh stop, and it is reported
once (`why=unknown-phase`, one marker whether or not the runtime can be read); only the runtime
showing the session stopped publishes it. A `logged` sidecar of a record that does not hold the stop is removed. A sidecar that cannot be removed is reported (exit 2). All /proc reads
go through one root. Each lane keeps the copy of its latest stopped launch, ordered by stop time, then launch, then
session name: a missing or earlier copy is rewritten (publication and repair alike), a later one
is left. A kernel lock (flock on
`<state>/launch/pg-session-resume.lock`) keeps two ticks apart: a second one prints that the
lock is held and leaves the work to the first.

Commands:

- `stop-done`: stop a live session whose lane status says DONE with a valid `HEAD`, quiet for
  `--quiet-s` (60); `--session <id>` restricts it to one session, `--delay-s` waits first.
- `reap`: stop a live session idle for `--idle-min` (30). `python -m plangraph.session_reap`
  stays the reaper for Claude jobs without a record.
- `tick`: `stop-done` then `reap`.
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

Ready and boot relaunches run `plangraph oversight handoff-check` before
claiming the handoff or launching a successor. A refusal leaves the session
and its retry eligibility intact.

The context guard's `ready` step also runs `plangraph handoff-form check <handoff>`
(`rust/plangraph-cli/src/handoff_form.rs`): exit 1 prints one reason per line and refuses
ready; a missing `plangraph` or one that does not know the command (exit 2) skips the check.
Run `plangraph handoff-form template` to print a valid starting handoff. Replace its sample
title and fill the applicable sections before marking the handoff ready.
The checker treats a code fence in a list item as a code block when reading headings.

### Late notes

A restart can start from the snapshot pair that `ready` saved (`<stem>.ready-snapshot.md`). When
the session changed its handoff or card after `ready`, the restart writes the changed lines to
`<stem>.late-notes.md` next to the original handoff (`+` new, `-` gone) and removes that file when
nothing changed. `plangraph resume-digest --role <role>` shows it under `== Late notes after ready`
(at most 40 lines). Notes about an earlier snapshot are not shown after the next `ready`. A note
that cannot be written is reported and does not stop the restart.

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

## Restart prompt

A restarted session gets exactly one restart line, `Restart from handoff <path>. Run
`plangraph resume-digest --role <role>` first.`, a blank line and the body of the source prompt.
Every leading blank line, earlier restart line and generated `Model:`/`Effort:`/`Caps:` preamble
behind such a line is removed; from the first other line on, the text is kept as it is.

```
pg-spawnd session-lifecycle restart-prompt --role ROLE --handoff PATH [--original PATH | --minimal] --output PATH
```

This is the same renderer for a caller outside `pg-spawnd`, such as a context watchdog. Without
`--original`, or with `--minimal`, the body is empty. A missing or unreadable source prompt fails
with `original_missing` or `original_unreadable` (exit 1) and `--minimal` with `--original` is a
usage error (exit 2). The output is replaced in one step, so a failure leaves the old file.

## Messages the predecessor did not take

`plangraph resume-digest --role <role>` ends with `== Carried messages`: the messages other
sessions sent to the predecessor that no turn of it took, each with sender, time, a message id and
the full text (secret-shaped parts redacted). So a message that arrived as the session stopped is
not lost.

The predecessor is the newest numbered session of the role in the launch records that is older than
the one asking. When it never answered (a start that was given up), the session before it is read
too, up to five. Transcripts are only read. The `enqueue` rows of the transcript are the messages.
A message counts as taken when it reached the input of a turn and an answer that began after that
exists; more blocks of an answer already under way do not count. The card's time plays no part: a
message no turn took cannot be in the card. The part is limited to 64 KiB and then says how many
more there are and in which file. When there is no predecessor, or its transcript is not on this
computer, a note says so.
