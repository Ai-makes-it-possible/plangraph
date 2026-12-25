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

The Bash guard refuses a push that skips the pre-push hook and may update a
`land/`, `batch/`, `lane/`, `train/` or `codex/batch-` branch: `--no-verify` and
its abbreviations, and a `core.hooksPath` override by option, environment or an
earlier `git config` in the same command. A dry run (`-n`, `--dry-run`) of those
branches is refused too, with its own message.

A repository named by `--git-dir`, `--work-tree`, `GIT_DIR`, `GIT_WORK_TREE` or
`GIT_COMMON_DIR` is not read, so a push there counts as skipping the hook. A
destination that cannot be read is refused: a mirror remote, a placeholder
filled by `xargs` or `parallel`, or a Git alias of an unread repository. A
refspec without a destination is also checked against `remote.<name>.push` and,
under `push.default=upstream`, the branch's upstream; it is refused when the
directory cannot be read.

Pushes with their hook and bypasses to other branches pass. There is no accept
path for a routing grant yet: the grant row grammar is not defined in this
repository. A `core.hooksPath` changed by an earlier tool call to a folder
without a `pre-push` hook is not detected. Scripts that a shell reads from
standard input, `find -exec` and `--config-env` values for push settings are not
read either.
