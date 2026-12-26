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

## Pushes that skip their hook (rule 3.55)

The Bash guard refuses `--no-verify` and its Git abbreviations on every ref,
including topic branches and tags, unless rule 3.55 covers the exact branch
update. A `core.hooksPath` override by option, environment or an earlier
`git config` in the same command also triggers refusal. Ordinary pushes run
their Git hooks. Dry runs (`-n`, `--dry-run`) without hook suppression still
screen `land/`, `batch/`, `lane/`, `train/` and `codex/batch-` destinations with
a separate message.

A repository named by `--git-dir`, `--work-tree`, `GIT_DIR`, `GIT_WORK_TREE` or
`GIT_COMMON_DIR` is not read, so a push there counts as skipping the hook. A
destination that cannot be read is refused: a mirror remote, a placeholder
filled by `xargs` or `parallel`, or a Git alias of an unread repository. A
refspec without a destination is also checked against `remote.<name>.push` and,
under `push.default=upstream`, the branch's upstream; it is refused when the
directory cannot be read.

The shared lookup reads `router/docs/decisions-log.md` at the configured data
checkout's `origin/main` after comparing it with the remote's live `main`.
Install `/etc/plangraph/push-grant.toml` with `schema_version = 1`, `remote_url`,
and `project`. Set the absolute checkout path with `data_repo` or the host's
existing `PG_DATA_DIR` or `PLANGRAPH_DATA_REPO` setting. The file and its parent
directories require root ownership and no group or world write access.

Rows are newest first. An issuing `One push grant (rule 3.55, D-…)` row binds
one full branch ref, one owner session, and one qualified lane item. The guard
uses an installation-owned `/etc/plangraph/push-guard-sessions.toml` to bind the
tool event's `session_id` to its Git workspace and lane item. Use
`schema_version = 1` and `[[sessions]]` records with `session_id`, `cwd`, `item`,
and `expires_unix`. Set `owner` when routing names the numbered seat instead of
the tool session ID. The guard requires one unexpired binding and a single
resolved branch destination. A newer positive GO ends the grant when it names the exact ref,
lane item, grant D-id, or PR explicitly bound by the grant. A GO whose scope
cannot be distinguished from the lane also ends the grant. Missing, stale,
or unreadable authority refuses. Force, deletion, bulk, mixed-ref and dynamic
pushes have no grant scope.

[`handoff-check`](fleet-sync.md#handoff-check) uses the same lookup when a card
line names a grant D-id. Scripts read from standard input, `find -exec`, and
`--config-env` values for push destinations are outside the command scanner's
coverage.
