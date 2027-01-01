# The pass command: how a session is told what happened while it waits

A session that has nothing to do waits with one command and reads in one place what happened meanwhile. The
command keeps the files of the scripts `run.sh` and `wait.sh`, so sessions on the scripts and on the command
can share one folder while they change over. Nothing types into a session's screen.

```
plangraph pass run [--dir DIR] ROLE NAME COMMAND...
plangraph pass wait [--dir DIR] ROLE [MINUTES]
plangraph pass note [--dir DIR] ROLE TEXT... [--urgent]
```

`ROLE` and `NAME` take letters, digits, `.`, `_` and `-` only, begin with a letter or digit and are no path.
`--dir` stands right after `run`, `wait` or `note`, so a command's own arguments are never read as it.

## The folder

`--dir`, else `PLANGRAPH_PASS_DIR`, else `pass` below the state folder of plangraph
(`$XDG_STATE_HOME/plangraph/pass`, without it `~/.local/state/plangraph/pass`). The command makes it for its
user only.

| File | Holds |
| --- | --- |
| `ROLE.events` | One line per event, `HH:MM` in UTC first. |
| `ROLE.seen` | How many of these lines the role has read. |
| `ROLE.urgent` | Lines that end a wait at once. |
| `ROLE.urgent.taken` | Urgent lines that a wait is printing. |
| `ROLE.lock` | Held by the one wait of the role. |
| `ROLE.NAME.PID.log` | The output of a command that `run` started. |

A line is added in one write under a lock, so two writers never lose a line or join two. A line that a cut-off
write left open is ended before the next one, and only ended lines are read. A file of the folder that is a
link or no regular file is refused.

On Linux the overseer must hold its wait lock for the notice check to report ready.
The check observes the lock without taking it. On other Unix systems a completed
wait counts as registration. A direct fallback notice remains pending until a new
`ROLE.seen` mark covers the same line in the original events file.

The pass folder must allow writes to the delivery record and event locks.
An existing events file can receive an asker's answer before its first wait.
A failed append leaves the selected destination on record for the next attempt.
Retrying the same saved answer leaves its original sequence in the Keeper.

To check the settings used by `plangraph owner serve --config FILE`, run
`PLANGRAPH_OWNER_WEB_CONFIG=FILE plangraph setup check --component pg-owner-web`. Missing settings or
an unavailable notice destination return 1. Settings that fail to read or validate return 2.
Keep the same settings file when correcting `pass_dir`. The service reads the old
default folder on the first upgraded start. If you also move from a custom folder,
set `previous_pass_dir` to that folder so pending answers remain eligible.
See [Moving the notice folder](owner-web.md#moving-the-notice-folder).

## run

Starts `COMMAND` detached and returns. When it ends, one line goes to `ROLE.events`:
`HH:MM NAME rc=N LOG | last line of the log`. `rc` is 128 plus the signal for a command that a signal ended and
127 for one that could not be started.

## wait

One wait per role; a second one is refused. It ends at the next full step of the clock (30 minutes, or
`MINUTES`); a rest shorter than half a step adds one step. With `ROLE.urgent` there it ends within 5 seconds.
It prints `URGENT: text` for each urgent line and removes the file, then `pass HH:MM UTC, N events` and every
line since the seen mark, and then stores the new count in `ROLE.seen`. An events file with fewer lines than
the mark says is read from its beginning. What a stopped wait had taken and not printed to the end, the next
wait prints first, at once; a newer urgent file stays for the one after it.

## note

Adds `HH:MM TEXT` to `ROLE.events`; with `--urgent` to `ROLE.urgent` too. Line breaks in the text become
spaces.

## Exit codes

0 when done, 2 when refused: a wrong name or form, a second wait, or a file that cannot be read or written.
The write service sends the owner's answers here ([how a session learns of a row](owner-web.md#how-a-session-learns-of-a-row)).

A pass wait reads the registered role of each holder and counts a verified holder once, with the provider and process identity of its current registration.
