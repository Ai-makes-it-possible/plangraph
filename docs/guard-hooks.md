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

## Coordinator compaction hooks

`pg-hook session-compaction GUARD_DIR` uses the session ID to find the private override
and its numbered launch record. Use `tools/hooks/install_hooks.sh --session-rust` to install
the executable. The [launcher profile](spawner-sessions.md#compaction-window-of-a-launched-claude-session)
registers it for `SessionStart` with source `compact`, `PreCompact`, and `PostToolUse`.

At the policy's `handoff_update_percent` of the compaction window, PostToolUse asks the
session once per window to update its handoff at the recorded `state_file` path.
PreCompact records whether the handoff changed since launch or the previous summary.
The summary goes ahead even when the file is stale, missing, or its freshness cannot be
verified. After compression, SessionStart directs the session to read the handoff and
its Markdown `Now` section first. Stale or unverified handoffs are called out at the
start of recovery with an order to complete them before any other work. Recovery names
and excerpts the handoff's `Now` section before the brief in a JSON response under
10,000 bytes. It names missing files and missing or empty sections, and reports when
the heading lies outside its 64 KiB read window.

PostToolUse uses `pg-spawnd context-usage TRANSCRIPT --compactions CURSOR_JSON` to read
context fill and incrementally count complete `compact_boundary` system rows. The reader
skips malformed and oversized rows, retains the count of readable boundaries and reports
the gaps. An unfinished scan exposes a lower bound that can establish a reached limit.
The hook orders handover at the fifth completed summary by default, or when the age
limit is reached. It repeats pending orders on PostToolUse after every compaction.
The successor starts with its own transcript and count. Clean scans and compactions preserve the recent diagnostic
history, so an intermittent incomplete row does not keep interrupting the session.
A recent direct operator turn holds PostToolUse notices for the launch's attendance window.
Attendance proof reads a bounded transcript head and tail, and the tail skips an initial
partial row. The hook preserves the watchdog's last hard-cap warning during attendance
and re-arms the notices when the lease ends.
In the ready command, replace `<handoff-path>` with the quoted path to the handoff you just wrote.
If the hook cannot record a compaction, its recovery response repeats any latched
count or age order with the full ready command outside the attendance window.
PreToolUse still checks the ready lock.

## Session hook installation

Run `tools/hooks/install_hooks.sh --session-rust` with the shared
`CARGO_TARGET_DIR` set. The installer adds `pg-hook` to the hook directory
and its checksum manifest. Register the guarded commands printed by the
installer's `--help` in the harness settings.

The host release build also compiles `pg-hook`: its crate marks it in
`host-binaries`, so the release publishes a copy to `~/.local/bin`, and
[host release activation](host-tools.md#host-release-activation) installs the
hook directory copy from the same build for a release with a candidate.

## Context guard transcript usage

The `guard-hook` binary wraps effective Claude Code PreToolUse guards with
a deadline and one incident record per outage. Build and wire it after a
scoped deployment GO. Its regression test reads the versioned effective
settings and exercises the Bash and context outage alerts. The fixture execution
runs in the Unix hook test suite.

The context guard reads transcript usage through `pg-spawnd context-usage
TRANSCRIPT`. It reports the latest usable main-session input and cache token
count from the last 256 KiB as JSON, or `null` when none is available.
Non-regular transcript paths, including FIFOs, return `null` without waiting
for a writer.
For opted-in coordinators, the same reader exposes the compaction count and scan cursor
to the [coordinator hook](guard-hooks.md#coordinator-compaction-hooks).
Assistant records marked `isSidechain: true` are skipped. Install the matching
`pg-spawnd` build with the updated hook. A missing reader, timeout or malformed
reply leaves usage unknown. Strict hook mode still applies to the other checks.
The [context watchdog pass](SESSION-LIFECYCLE.md#context-watchdog-pass) takes the same
reading with the same code, inside `pg-spawnd`. The same module finds the transcript of a
session (`newest_transcript`): the newest file named after the session in any project folder, since
a worktree switch moves it. The watchdog pass and the agent inventory both use it.
The context-guard fixtures use nextest's runtime daemon path when run from an archive.

## Transcript credential watchdog

Run `pg-hook secret-watchdog CONFIG_DIR TRANSCRIPT SESSION BYTE_OFFSET` from a
trusted host process. It scans newly appended bytes for the first 12 bytes
of regular `.key` and `.token` files in the supplied Plangraph config
directory. The scanner includes overlap for a prefix split across scans.
Each matched file emits one JSON alert with the file basename and session
identifier. The caller owns the transcript cursor and routing delivery.
The scanner reports an unreadable credential by basename on stderr and
continues matching readable files. Use zero for the initial scan or after
transcript rotation.

## Agent implementer route guard

`pg-hook agent-writer-route` runs on `PreToolUse` for `Agent` in this
checkout. An implementer role header requires a `Route-Run: <run-id>` line
in the opening paragraph. The hook reads that run from the spawner state
directory and admits the prompt when the implement route recorded a no-leg
refusal. A missing or ineligible record produces an exit-2 diagnostic.
The registration blocks when the hook binary is unavailable.

## Session credential read guard

The project Claude settings register `pg-hook secret-read` as a blocking
`PreToolUse` hook with matcher `Bash|Read|Grep`. Install the binary with
`tools/hooks/install_hooks.sh --session-rust` before using these settings.
The guard checks direct reads and shell file operands against
`secret_paths.json`. A Grep call without a path uses the session working directory.
Recursive Grep searches are checked for credential directories below the search root.
The guard follows literal directory changes and Bash directory stack operations, including
the `--` option boundary. It validates directories before applying logical parent components
and before entering a stack entry. Rotating to the current directory rechecks it and updates
the previous directory. After `cd -` with an unknown previous directory, the guard refuses
printing commands with unresolved relative operands. In clustered `cd` options, the last
`L` or `P` selects logical or physical paths. Search exceptions follow option arity and output
mode, including abbreviated GNU grep and ag values and ripgrep's JSON mode. The ripgrep value
table targets 16.0.0, including the legacy `--maxdepth` alias. The guard checks
brace alternatives and ranges before tilde expansion. It resolves symlinks before checking parent
components and preserves the closing quote when an ANSI-C control escape has no operand. It checks operands
around descriptor redirects, inspects shell commands after attached options, and checks
command substitutions inside double-quoted words and expandable here-documents. The tokenizer
keeps case-pattern parentheses separate from substitution delimiters. Timed case
commands keep their headers intact, and a word expanded by substitution counts
as part of the containing command when recognizing reserved words. Process
substitutions follow the same rule.
The fleet-bus inventory and sourcing files outside the credential paths are
allowed. Refusals name the affected path. Use `ls` to
list names and `test -s`, `stat`, or `wc -c` to inspect file metadata.
Report a credential print as `SECRET-PRINTED <file>` using only the file name.

The hook test suite publishes fake executables, the fixture `commit-msg` binary
and the fixture pre-push hook through the shared Rust writer. The workspace
guard checks literal and computed modes and direct file copies. Its exemptions
identify existing production publishers and fixtures that copy data for reading.
