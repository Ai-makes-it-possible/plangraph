# The handoff card check (`handoff-check`)

`handoff-check` validates the fixed status card that a session writes next to its handoff file.
The context guard's `ready` step runs it, so it is a binary of the release
(`rust/plangraph-cli/src/handoff_check/`) and needs no router data checkout.

```
handoff-check <card> [--log]
handoff-check <card> --check-card-json
handoff-check --version
```

Exit 0: the card passes. Exit 1: one plain reason per line. Exit 2: usage.

`--check-card-json` prints the reasons as a JSON array (`[]` when the card passes) and writes no
worklog; it is the form for a watchdog that asks about an existing card.

## The card form

At most 40 lines. Line 1 is `# <role> card · <session-name> · <YYYY-MM-DDTHH:MMZ>`. Then these
eight `##` headings, in this order, each with at least one line (`- none` when empty): Goal,
Keeper, Done, In flight, Planned, Open, Traps, Drill-down. A `## Done` line is
`- MM-DDTHH:MMZ KEY|D-nnnn sha|PR#n evidence`; the sha is `-` when nothing was committed.

The checker never reads `*.token`, `*.dsn`, `.credentials*` or the plangraph configuration
(its `liveness/` excepted), and it redacts secret-shaped text in every line it quotes. A card of
more than 65536 bytes is refused.

## In flight lines

Each `## In flight` line is judged by what it names, and a refusal quotes the line:

| Names | Refused when |
|---|---|
| `pid <n>` | no such process |
| `run <hex, 8 or more>` | no queued or running spawner run has that id or prefix |
| a path ending `.log`, `.out`, `.err`, `.status`, `.jsonl` or `.txt` | it does not exist, or one of its last 3 lines reads as an error |

A live pid or run excuses only the log of its own line, never another dead pid or run on it. A
line that names none of the three is not judged. Run records are read from the spawner state
(`PLANGRAPH_SPAWN_STATE`); a running record whose processes are provably gone from this computer
counts as not running.

A line that names another computer of `hosts.json` by id or alias has its pid and log checked
there over SSH. A computer that does not answer, and run records that cannot be read, leave the
line unknown, never dead: the card can pass, and the output says `not verified` with the line.

## Live children and subagents

The card of a role must name in `## In flight` every live child of that role:

- a session launched with `--parent` naming the role: by its full session name. It is read from
  `launch/sessions/<name>.json`, `launch/children/<role>.txt` and the role record under
  `ROUTING_STATE_DIR`, and it is live while the session list of its computer shows a running
  session of that name;
- a queued or running spawner run that a session of the role started: by its run id, or by a
  prefix of 8 characters or more that fits no other live child run.

The reason names the child, its worktree, its status file and the last line of that file. When a
computer or its session list cannot be read, its recorded children stay required and are marked
`liveness unknown`.

A card is also refused while the job state of its session lists a subagent in flight, because a
subagent ends with its session. A background shell does not count.

`plangraph resume-digest --role <role>` prints the same children under
`== Children of <role>`, so the successor takes them over.

## The worklog

`--log` appends the Done lines of a passing card to `FLEET_WORKLOG` (default
`~/.local/state/fleet/worklog.jsonl`) as `{ts, role, session, item, ref, evidence, src}`. A line
is identified by its month, day and time, id, ref and evidence, so a retry, another card file or
another session appends nothing twice. The file is locked while it is read and appended to.

## Installation

The release installs `handoff-check` next to `plangraph` in `~/.local/bin`
(`deploy/manifest.toml`). A host that linked the script of the router data checkout has that
link replaced: the release retires it where it publishes, and a rollback restores it.
`host-sync` repoints such a link when it comes earlier on `PATH`, and fails on any other
executable that shadows the installed checker.

The guard finds the checker on `PATH`. `AUTOOS_HANDOFF_CHECK` names another executable.

## Log

Every run that reads a card appends one line to `site-commands.jsonl` in the plangraph state
directory: the command, the exit code, the number of reasons and the number of lines not verified.
