# Fail-closed PreToolUse guards

`guard-hook GUARD TIMEOUT_MS PATH` forwards the guard's healthy result,
including structured denials and exit-2 denials. It runs Python guards through
the host Python interpreter and runs native guards as executables. Infrastructure
failures exit 2. The runner emits `GUARD-OUTAGE` once per guard outage and writes
the incident to `$FLEET_STATE_DIR/guard-outages/GUARD.alert`. A subsequent
healthy policy result clears that marker. The collector of host logs can also
read the first notice from the hook's stderr.

The Bash runner refuses a `pgrep -f` or `pgrep --full` (including long-option abbreviations) command inside a
shell wait loop, including common wrappers and substitutions. These searches
can match other writers on the same host. Have the producer write a file
marker, then run `plangraph wait files --result done.json --deadline 3600`.

Use Claude Code 2.1.295 or newer and set `onFailure` to `block` on the
effective PreToolUse entries. This covers a runner that Claude Code itself
cannot start or run within its timeout. Allow the runner to time out first so
it can record its incident. A host already using `context_guard.py` can pass
that file. A host with per-session thresholds uses `ctx_guard_session.py`.

For a scoped fleet rollout, use the tested hook entries from the effective
settings fixture for the host version. Replace the managed Bash, context,
and turn-budget entries. Preserve other hook registrations when layering the
settings. Verify the effective entries on each deployed host.

- [Claude Code 2.1.323 settings fixture](../rust/pg-hook/tests/fixtures/claude-hook-settings/2.1.323.json)
- [Claude Code 2.1.329 settings fixture](../rust/pg-hook/tests/fixtures/claude-hook-settings/2.1.329.json)

## Session guards

Run `tools/hooks/install_hooks.sh --session-rust` with the shared
`CARGO_TARGET_DIR` set. The installer adds `pg-hook` to the hook directory
and its checksum manifest. Register the guarded commands printed by the
installer's `--help` in the harness settings.

The host release build also compiles `pg-hook`: its crate marks it in
`host-binaries`, so the release publishes a copy to `~/.local/bin`, and
[host release activation](host-tools.md#host-release-activation) installs the
hook directory copy from the same build for a release with a candidate.

### Lesson Stop hook

Register `pg-hook lesson-stop` for `Stop`, including continuation Stop
events. It reads the session transcript and exits 2 while it finds unrecorded
signals. The diagnostic gives each signal's ID and kind. Transcript content
stays local.

Record resolutions in `lesson-<session_id>.tsv` under
`PG_LESSON_LEDGER_DIR`. The default directory is
`$XDG_STATE_HOME/plangraph/lessons`, falling back to
`$HOME/.local/state/plangraph/lessons`. Each row contains the signal ID, a tab,
and either a new keeper LE key or `attached to <key>` for an existing item.
For example, pair `tool:tool1` with `plangraph:LE-COMMAND`. Each entry resolves
its own signal. Message IDs use transcript line and content-block positions.
Keep the ledger outside the repository.

The hook recognizes Claude and Codex tool failures and Claude teammate
messages with a leading `BLOCKED`, `FAIL` or `CORRECTION` status. Start
operator corrections with `Correction:` to record them as signals in either
transcript format.

### Routine messages to routing

`pg-hook message-route` runs on `PreToolUse` for `SendMessage`. A message to the
routing role (`routing` or `routing-NNNN`) whose first word is `ACK`, `DONE`,
`FILED`, `MERGED` or `STATUS` (upper case) is refused with exit 2 and appended as
one line `- <UTC time> <sender>: <text>` to `L0.md` in the inbox directory the router
heartbeat reads: `$ROUTER_INBOX_DIR`, else `$XDG_STATE_HOME/routing/inbox` (default
`~/.local/state/routing/inbox`), whatever `ROUTING_STATE_DIR` says. Routing reads it at its
heartbeat instead of waking.
`BLOCKED`, `GO-REQ`, `FAIL`, `INCIDENT` and operator relays are delivered. The sender is
the `session_name` of the launch record whose `session_id` matches.

The hook diverts only on a host that feeds the router: the inbox directory must hold the
heartbeat's `offsets.json` with a usable offset for `L0.md` (a number up to the file size).
Without that file the message is sent; with `offsets.json` but no `L0.md` entry the hook
creates an empty `L0.md` and sends the message, so the heartbeat records its offset and
skips no later line; an offset beyond the file size (the heartbeat restarts such a file at
its end and skips what was filed) also sends the message. A message the time guard below
refuses is never filed. Each
diversion adds a row `{ts, day, sender, to, word}` to `diversions.jsonl` beside it; count
per day and sender with `jq -r '[.day,.sender]|@tsv' diversions.jsonl | sort | uniq -c`.
If that row cannot be written the line is still filed and the send is still refused.
The hook reads files only (under 50 ms) and fails open on any error.

Refusing a message to an old counter name and forwarding it to the live session needs the
confirmed live name that `fleet-name` reads (`claude agents --json`, seconds); it is not
done in a hook and stays open as `plangraph:LE-PEER-MESSAGES-ADDRESSED-BY-STALE-SESSION-NAME`
(slice `plangraph:LE-PEER-MESSAGES-ROLE-ADDRESS-AND-FORWARD`). The routing wake by the state-shadow
digest waits on `plangraph:SSA-A2-SHADOW-DIGEST` (slice `plangraph:LE-ROUTINE-MESSAGES-DIGEST-WAKE`).

### Agent message timestamps

Register `pg-hook message-time` for `PreToolUse` on the shell tool; it checks a literal
`fleet-msg send` invocation. On `SendMessage` register `pg-hook message-route` instead of
`message-time`: it runs the same check on the message field and files a routine line on one
clock reading, so no second hook can refuse a message it has already filed. The fleet client also checks the resulting message before it loads
the transport for CLI sends and MCP `fleet_msg_send`. It finds the
default installed binary automatically. Set `PG_MESSAGE_TIME_HOOK` to an
absolute executable path for a custom install.

The guard checks `HH:MMZ` and `HH:MM:SSZ` against the current UTC time and refuses one that is
more than two minutes from it either way (around midnight too). A dated ISO instant carries its
own date and offset and must be within two minutes of the clock the same way, so a message
cannot cite an earlier instant: say "earlier" or give the date alone. A placeholder such as
`05:4xZ` or `2026-11-24T05:4xZ` is always refused: state the real time. A refusal identifies
the timestamp and exits 2.

`.claude/settings.json` registers `message-route` on `PreToolUse` for `SendMessage`
through the guarded form `sh -c 'test -x "$1" || exit 1; exec "$1" <mode>'
_ "$HOME/.local/share/plangraph/hooks/pg-hook"`. The `onFailure: block` setting
blocks the message if the executable is missing or the hook fails. The registration covers sessions whose
working directory is in this repository; a session elsewhere (plan-order, plan-roadmap) needs
the same entries in the fleet launch settings of the data repository
(slice `plangraph:LE-SENDMESSAGE-HOOKS-REGISTERED-ON-FLEET-HOSTS`). `rust/pg-hook/tests/settings_registration.rs` runs the registered commands. The
fleet client and `fleet_msg_send` check the text themselves.

The `Bash|Read|Grep` hook blocks on failure. If its executable is absent,
the hook prints its path and the recovery command
`tools/hooks/install_hooks.sh --session-rust` on stderr. Run the recovery
command from the checkout with the host's shared Cargo target configured.

Read git times as UTC: `git log --date=iso-strict` or `TZ=UTC git log --date=format-local:%H:%MZ`.
A bare `--date=format:` prints the committer's offset (`+01:00`), which is not `Z`.

### Session compaction

Register the advisory for Claude Code's `SessionStart` with matcher `compact`
and for all `PostToolUse` events. Merge these entries into the participating
sessions' effective settings. Replace the placeholders with absolute paths to
the Plangraph checkout containing the guard and to the fleet policy file.

```json
{
  "hooks": {
    "SessionStart": [
      {
        "matcher": "compact",
        "hooks": [
          {"type": "command", "command": "cd '<plangraph-checkout>' && pg-hook session-compaction --policy '<policy-file>'"}
        ]
      }
    ],
    "PostToolUse": [
      {
        "matcher": "*",
        "hooks": [
          {"type": "command", "command": "cd '<plangraph-checkout>' && pg-hook session-compaction --policy '<policy-file>'"}
        ]
      }
    ]
  }
}
```

The hook selects the exact `FLEET_SESSION_NAME` in `compacting_roles`.
An empty role object uses five compactions and 86400 seconds. Set positive
`max_compactions` and `max_age_s` to override those limits, or set `orders`
to the folder holding the handoff and `state.md`. The default orders folder
is `$HOME/.local/share/plangraph/handoffs/<role>/`. Relative custom paths
resolve from the hook command's working directory.

Each compaction supplies the count and reminds the session to reread its
orders. The fifth compaction or the first event at or after 24 hours from
the first observed event adds a handoff order, with further tool-use orders
at most hourly. The hook prints paths only and resolves
`tools/hooks/context_guard.py` from its command's working directory for the
guard's `ready` invocation. Subagent events are ignored.

State lives under `$XDG_STATE_HOME/claude-hooks/session-compaction/`, using
`$HOME/.local/state` when the variable is unset or empty. Each session ID
gets a private folder with its initial timestamp, compaction journal, and
last order timestamp. Hook errors exit successfully and report one
diagnostic on stderr. Missing or unreadable policy files and unlisted roles
are silent.
