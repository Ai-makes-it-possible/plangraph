# Rust hook shadow harness (RUST-HOOKS slice 1)

The crate also provides the independent `checkpoint-size BASE HEAD` packaging
gate. Run `cargo run --manifest-path rust/Cargo.toml -p pg-hook --bin
checkpoint-size -- BASE HEAD` from the checkout root. It reports committed PR
diff bytes and file count and refuses at 100,000 bytes or above or over 25 files
(exit 1; measurement errors exit 2). The phase-batch skill requires splitting
oversized packages into stacked checkpoints before pushing or launching seats.
See [budget, evidence and remaining experiment work](checkpoints/checkpoint-size.md).
This command is separate from the shadow harness and does not install a hook.

Run `pg-hook shadow ENTRY LOG_PATH PYTHON_HOOK_PATH` with the original payload on stdin.
Python runs without added interpreter flags, preserving sibling imports, `PYTHONPATH`
and user-site behavior. `PG_HOOK_PYTHON` can select an absolute interpreter path;
relative or empty overrides are refused with `PG_HOOK_PYTHON must be an absolute path`,
a best-effort JSONL harness fault and exit 0. Otherwise the default is `python3`.
RUST-HOOKS slice 1 is Unix-only; non-Unix test branches are gated with `cfg(unix)`.
A new `rust/pg-hook/tests/*.rs` file starts with `#![cfg(unix)]` unless `tests/portable.txt` lists it;
The Rust test `tests/unix_header.rs` names files that lack the line. The native Windows CI
job targets the spawner and worker core packages.
The guard-hook tests give a guard that must finish a 20 s budget, so a loaded host reports "crashed", not "timed out".
The deployed Bash runner checks for full-command-line process waits before
passing the original payload to Python. See the [PreToolUse guard](guard-hooks.md).
Python's exit code, stdout and stderr remain authoritative; Rust errors, unwind panics
and log-write failures cannot change that result. Logs append JSONL `{entry, same, py, rust}`;
successful outputs use the existing parity fields `exit`, `stdout`, `stderr`.
Both implementations receive identical raw stdin bytes, even for invalid UTF-8.
CLI usage mistakes and internal failures (including stdin reads or Python spawn)
fail open with exit 0; an executed Python hook's status still wins. On Unix, signals
are encoded as 128 + signal in both the returned status and the parity comparison;
other platforms retain their native exit codes, without claiming Unix signal parity.
If the platform provides neither a code nor a Unix signal, `py.exit` and `same` are
`null` and the CLI fails open with exit 0, never inventing a comparable exit code.
Rust failures use `error` or `panic`. The `bash_guard` entry compares input size and
event validation in permissive and strict modes. JSON the Rust parser cannot read
and Bash commands that need scanning report `status: NotImplemented`, as do the
four pending entries `fleet_inject_pre`, `fleet_inject_post`, `fleet_report` and
`ctx_guard_session`. Supply the matching Python script explicitly (`fleet_inject.py`
serves both inject entries). No settings or switch wiring is installed.
Harness faults add `harness: {error}` and `same: null` rather than a false parity
comparison; unavailable Python/Rust observations are `null`. Spawn, stdin read/write,
wait and harness unwind failures are accounted for when the log is writable.
Pending, failed and panicking Rust hooks have no decision: their status/error/panic
details remain in `rust`, but `same` is `null`, never a manufactured mismatch.
An early Python stdin close still preserves its completed output and status.
Only a valid shadow invocation with a known entry and nonempty log path can arm
the panic log; malformed arguments cannot select a fault-record destination.
Logs contain hook outputs: on Unix the harness creates them with mode 0600 and
tightens existing log permissions before appending. Log paths are explicit arguments.
`cd rust && cargo test -p pg-hook` runs isolated replay tests and loads the real
`tests/hooks/parity_payloads.json`: recorded Python outputs are the differential oracle.
The driver keeps `{TOK}` symbolic (no secret-shaped strings are constructed),
substitutes `{TMP}`, seeds temporary files/HOME/state,
maps historical `fleet_inject`/`context_guard` names, and skips absent Rust decisions
(including NotImplemented, errors and panics), consistent with production JSONL.
The driver checks all five comparable Bash event cases against their recorded
Python outputs. The CLI fixture also runs the Python Bash guard for both modes,
including the 8 MiB input limit. The driver injects no-op test hooks for the 11
recorded no-op report/session cases and a different-output hook for 12 negative
comparisons. Both inject aliases also run
through independent no-op test hooks: all six inject cases produce comparisons,
including two intentional seeded-inbox mismatches and four matches. Together these
exercise every one of the 29 corpus cases and the comparator
without claiming that pending production hooks have passed parity. Replay tests
resolve Python with the Rust test helper before clearing the environment. Override CLI
tests select that absolute interpreter in place with no PATH. The default-interpreter import regression uses a
temporary Unix PATH containing only a symlink to the resolved interpreter.
Replay helpers use `-I`; CLI tests clear the environment and use temporary HOME/state.
The commit-message fixture tests drop every inherited `GIT_*` variable so they cannot act on the hook's own repository.
Before Git invokes the copied commit-message hook, the fixture publishes it through the shared atomic writer
and probes process startup with the bounded text-file-busy retry. A successful startup confirms that any
write descriptor inherited by a concurrent fork has closed.
The isolated-interpreter CLI regression supplies `-I` through a test-only Unix shim,
never through production arguments. Import regressions explicitly seed sibling and
`PYTHONPATH` modules. Echo fixtures use binary streams. Windows corpus substitution
and interpreter discovery are deferred: there is no verified `pg-hook` Windows test
result at the reviewed head, so the `rust-windows` job does not run `cargo test -p pg-hook`.

The file-size boundary fixtures in `rust/pg-policy/tests/pushed_tree.rs` run the real
pre-push hook with a committed source cap of 1,000 lines in the temporary
repository. The hook accepts a 1,000-line source file and refuses a 1,001-line
source file at that cap, even when the pushing checkout exempts the larger file.
The pre-push fixtures supply the Cargo-built `pg-policy` binary, the full hook tests a stand-in through
`PG_CHANGELOG_DOCS_BIN`: the changelog check has 60 seconds, too few for the nested Cargo build it would start.

The `git_install` pre-push fixture holds a managed target's exclusive lease and sets
`PLANGRAPH_CARGO_LEASE_WAIT_SECS=1`, so the hook's refusal of a held lease is seen after one
second. A caller can only shorten the hook's 30 minute wait. A staging test takes the exclusive lease before the hook runs, which proves the preparation released its build lease.

The `rust/pg-hook/**` rule maps the hook crate to this doc. The shared workspace
manifest and lock file remain unmapped under the docs map's shared-file policy.
The commit hook checks the staged tree with CI's Rust docs-map policy. Its test publishes
the gate script through the shared fixture writer. The writer gate also verifies the changelog.
Merge policy tests retain the unique crate-local mapping and its existing doc,
and preserve all workspace members in main's path order, including `pg-reap`.
Hook ports, property tests, 14-day zero-diff observation, rollback canary and settings
integration remain deferred; the production switch belongs to **RUST-HOOKS-SWITCH**.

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

## Git commit messages

Run `tools/hooks/install_hooks.sh --git` with the host's shared
`CARGO_TARGET_DIR` set. It builds the Rust `commit-msg` executable, installs it
into the checkout's `tools/hooks`, and sets worktree-scoped `core.hooksPath` to that directory
(including its existing pre-push). Re-run after changing the Rust entry point or validator.
The installer snapshots `tools/ci_commit_gate.py` into the ignored
`tools/hooks/.commit-msg-gate`; the binary calls that installed validator: both CI and Git use `message_violations` for Writer, strict Hand-Edit,
and `Changelog: skip (<reason>)` validation. An active merge (`MERGE_HEAD`) bypasses trailer checks and still runs the staged docs-map check.
Missing files, interpreters, and failed Git probes refuse the commit.
Git editor comments are stripped for validation with `git stripspace --strip-comments`
(respecting `core.commentChar` and `core.commentString`); the original message file stays intact.
Unmanaged editor commits exclude Git's verbose diff section. A managed editor
commit on Linux also excludes that section when the hook can confirm verbosity
from Git's invocation. Managed commits use the editor scissors setting when
selected. When the hook cannot confirm whether Git will cut at an exact
scissors marker, both possible cleanups must agree before it rewrites the message.

Git does not tell commit-msg whether the invocation is `--amend`. Once
`MERGE_HEAD` is gone, amending a trailerless merge requires adding attribution
or using Git's explicit `--no-verify` override. Inferring an amendment from
HEAD or matching messages would also exempt new non-merge commits after a merge;
the hook keeps those guarded. CI still exempts all actual merge objects.

The installer enables `extensions.worktreeConfig` and writes only the current
worktree's hook path. Removing that worktree leaves other worktrees' hooks intact.
The existing `check_push_gate.py --install` accepts the equivalent absolute path
and also preserves worktree scope. Scissors detection supports Git's automatic
comment-character selection.

The validator snapshot survives branch switches to revisions without the new
CLI subcommand. It is generated from the shared source at installation, never
maintained as a second policy implementation. The hook path is relative within
the worktree, so moving a worktree preserves its hooks. No-editor commits keep
comment lines under Git's default cleanup; editor `auto` prefixes are inferred
from Git's generated comment block when no scissors line exists.

Managed worktrees use `commit-msg --install-managed CHECKOUT`; every
[writer launch](operations/spawner-writer-launch.md#writer-clone-hooks) runs it. Reinstall repairs
dangling links to a managed generation's executable and preserves missing custom
pre-commit targets so they can be restored. The Rust pre-push shim looks in the
Cargo bin directory first and prepares protected policy before delegating to the
existing hook. The policy build holds the host's shared Cargo target lease and releases it once the
staged policy and its digest exist, so the hook it starts can take the exclusive lease of the same
target. The prepared checkout resolves a relative local origin from the
source checkout and keeps Git remote transport addresses unchanged.
The policy build releases its lease after recording the private executable's
digest. Preflight can then take the target exclusively. Linux native pushes
reuse the worker's verified copy and still run the Git checks.

Deploy compatible builds of `pg-spawnd`, `commit-msg` and `plangraph` together
for managed hook protocol `plangraph-managed-writer-hooks/1`. Before a native
push, the worker verifies the run owns the worktree and compares both hooks
with the staged installer. It accepts the previous generation, when one exists, only for replacement.
Refresh checks the installer inputs against one protected revision. A
configured drive alias must resolve to the owned worktree. Missing hooks
or an unsafe installation stop publication.
A hook refuses a CLI that answers another version before building policy. Check
the CLI on the push host if the hook reports a version mismatch.

The launcher's identity supplies the managed Writer trailer after Git message
cleanup and staged validation. Independent commits supply explicit attribution.

The commit-msg binary reads the installed validator's trailer block and value
violations through a JSON bridge. It accepts policy trailers followed by a separate
attribution paragraph, using the same maximal trailing trailer-shaped paragraphs
as CI and the changelog/docs checker. A `Plan-Item`, `Writer`, `Hand-Edit`,
`Changelog`, or `Gate-Edit` key outside that block refuses the commit and names
its line in the cleaned message. Value validation still runs, so misplaced keys
cannot hide malformed attribution or skip reasons.

Rust hook tests construct Git commands through `pg_worker_core::git_test_support` so pre-push repository redirects cannot affect fixture init, config or commits. Fixture commands refuse the source repository and its linked worktrees.

The hook installer supplies a pre-commit public scrub and a commit-message gate.
The installed pre-commit checks staged files against the site word list described
in [Public repository](PUBLIC.md). Native writers also get a staged whitespace
check. The writer passes its assigned item keys in
`PG_WRITER_PLAN_ITEMS`. The message hook validates the proposed index and
message with the shared trailer, test-removal, documentation, and private-word
checks and checks formatting on the staged Rust tree. A commit-message refusal leaves a private diagnostic for the native writer supervisor. Setup recognizes managed pre-commit binaries
by their installer and writer-gate strings and preserves custom hooks. The commit-message gate also
checks staged whitespace. It checks the staged candidate with the shared
language policy and the worker's pinned base. A Python freeze refusal names
the affected file, gives the Rust port instructions, and records the diagnostic
for the worker. Both regular and lab writer launches supply the base and a
writable refusal path. The worker records unresolved refusals and can resume
the same writer session up to twice with the Rust port brief.

## Pre-push tree isolation

The pre-push hook checks whitespace from the merge base of `origin/main` to
each proposed branch head, using attributes from that head. An inherited
whitespace error in that range refuses the push even when the invoking
checkout is clean. The hook prints Git's location and rule while omitting
the offending source line.

Pre-push measures every pushed head with `check_file_size.py --head`, including
that tree's `.filesize-allow` and `.filesize-baseline`. Scrub reads committed
blobs and the public rules from each pushed head; private word lists and explicit
operator rules remain external configuration. The pushing checkout's files do
not grant exemptions or create file-size failures for another branch.
The size boundary accepts 1,000 lines and refuses 1,001; tests exercise the pushed
blob through the actual hook path.

Preflight runs in a temporary detached worktree of each pushed head, including
when the pushing checkout has dirty files at that same revision. Git's local
hook environment is removed for the child so repository discovery selects the
temporary worktree. Cleanup runs after successful checks and failures. The
pushing checkout's Python interpreter remains available to launch preflight.
Rust regressions in `pg-policy`'s `pushed_tree` integration target exercise these
paths by feeding the real hook Git's ref records from isolated repositories.
The managed hook builds `plangraph` from the protected base beside the policy tool, under the build lease and before the hook clock starts, and passes it as `PLANGRAPH_CI_BIN`; preflight only reads host load and busy facts from it, so a candidate cannot change the policy that judges it. The build clock counts only a build that stands still: it prints nothing and uses no processor for fifteen minutes (the processor time of a compiler of the same user that writes under the build target counts, also outside the build group, as the compiler cache service runs it), or runs beyond one hour; what the build leaves running in its group is stopped when it ends; waiting for the lease and compiling are not counted. A program built from the identical protected commit by the same toolchain (its `cargo -vV`, the build target, the compiler and its wrapper, and the compiler flags) is reused from a private folder beside the build target the caller leased, and a lease the caller already holds ends before the push on a reuse as on a build (the last six commits, none unused for two weeks); every reuse checks that the folders and files are the user's own, private, no links and no second name, and that the file matches the digest stored beside it, and anything else is built anew; a reuse also removes the entries past the age and the number, but only folders named like an entry of this cache, and never below a cache folder that is a link or not the user's own. The build target is shared, so a program counts as this build's only when a second run of the same build command finds it up to date and names the same executable; otherwise the copy is taken again, three times at most. The build folder named by `CARGO_BUILD_BUILD_DIR` counts like the target for the compilers that keep the clock alive; a compiler of another build into the same target still counts (the hour limit ends a build that only waits for such a lock), and off Linux only output counts as progress. `PG_POLICY_BIN` and `PLANGRAPH_CI_BIN` from the caller's environment are still ignored there. The changelog and docs step of the push check (D-653) runs in the Rust open-PR check with the prepared, digest-checked policy program and starts no Cargo; it has sixty seconds, and no program, a failed run or the time limit is a line of warning and never a refusal, while the steps that refuse keep refusing on their own time limits.

The `guard-hook` binary wraps effective Claude Code PreToolUse guards with
a deadline and one incident record per outage. Build and wire it after a
scoped deployment GO. Its regression test reads the versioned effective
settings and exercises the Bash and context outage alerts. The fixture execution
runs in the Unix hook test suite.
[Fail-closed registration](guard-hooks.md)

The context guard reads transcript usage through `pg-spawnd context-usage
TRANSCRIPT`. It reports the latest usable main-session input and cache token
count from the last 256 KiB as JSON, or `null` when none is available.
Non-regular transcript paths, including FIFOs, return `null` without waiting
for a writer.
Assistant records marked `isSidechain: true` are skipped. Install the matching
`pg-spawnd` build with the updated hook. A missing reader, timeout or malformed
reply leaves usage unknown. Strict hook mode still applies to the other checks.
The [context watchdog pass](SESSION-LIFECYCLE.md#context-watchdog-pass) takes the same
reading with the same code, inside `pg-spawnd`. The same module finds the transcript of a
session (`newest_transcript`): the newest file named after the session in any project folder, since
a worktree switch moves it. The watchdog pass and the agent inventory both use it.
The context-guard fixtures use nextest's runtime daemon path when run from an archive.

The hook test suite publishes fake executables, the fixture `commit-msg` binary
and the fixture pre-push hook through the shared Rust writer. The workspace
guard checks literal and computed modes and direct file copies. Its exemptions
identify existing production publishers and fixtures that copy data for reading.

## Detached HEAD audit

The installed `post-checkout` and `reference-transaction` stubs start the HEAD audit in its own
session and exit without waiting for it or passing on its output. An external `timeout` ends the
audit after one second, the installer replaces the earlier foreground stubs, and at most four
audits that could not be ended run at once; later moves start none.
`cargo test -p pg-hook --test prod_audit_detached` checks this, see
[the test notes](TESTING.md#the-detached-head-audit-tests).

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

## CI changelog regression fixture

The changelog job uses the first parent on a main dispatch. A lane dispatch
fetches `origin/main` and lets the checker resolve the merge base. The Rust fixture exercises a multi-commit lane after
main advances, with and without a changelog fragment in its first commit.
The same test target checks the required jobs and the file-size ratchet. It pins the `if` of each
always-on job, which includes that a scheduled run skips the job when
[main already holds full coverage](ci-gate.md#queue-and-scheduled-coverage).
Regular pull requests run the [repository guards](ci-gate.md#pr-repository-guards) even on full-result reuse.
Classified docs-only heads use the native changelog check on both workflow events. The
[spec skill-link check](ci-gate.md#pr-repository-guards) follows the changed files instead.

The ready test fixtures generate their handoff with the checkout-built Rust CLI.
The Rust integration test runs the hook directly with an isolated tool path.
The fleet helper supplies `PLANGRAPH_CI_BIN` to pytest. Local pytest can receive
that executable or build it from the checkout with Cargo.
One ready fixture leaves `AUTOOS_HANDOFF_CHECK` unset and finds the built
[`handoff-check`](fleet-sync.md#handoff-check) on `PATH`, as a host does.

Writer prompt parsing looks for skill frontmatter in the first 12 lines of
the opening brief and allows a title before it. The Bash wait parser also
recognizes flags for matching the full process command line.

On the controller, set `PLANGRAPH_CONTROLLER_TEST_HOST` to the registry ID of
the remote test host. The Bash guard refuses whole-suite Cargo and pytest
commands and prints the corresponding `plangraph host-run` invocation. It
recognizes explicit pytest test paths and attached or separate `-k` and `-m`
selectors, and resolves the suite root from the working directory at the test
command. It follows literal shell-local directory changes, the shell's timing keyword,
directory stack commands, and command-local wrapper overrides. Pytest and Playwright
option values are consumed before path selection. Optional pytest values leave
following flags and the option separator intact. It also recognizes `py.test`, Python
module invocations, and `uv run` wrappers with package and dependency group options. Workspace-wide
`cargo test` and `cargo nextest run` use the same rule, including the `t` and
`r` aliases. The parser consumes Cargo
build options and their values before recognizing test filters. A standalone nextest name expression
such as `-E 'test(=checks::one_case)'` qualifies as a targeted run.

## Pre-push open PR check

The Git hook checks whitespace and trailers for each pushed branch tip.
`plangraph pre-push-open-pr` then checks incoming merge parents in Rust.
The exact destination `refs/heads/alpha` skips the check without querying
GitHub. Writer refs may merge history reachable from their recorded launch
base or published `origin/main`. The native writer passes the immutable launch
SHA in `PLANGRAPH_WRITER_LAUNCH_BASE`. The rule covers the first push,
including before any PR exists or when GitHub is unavailable.

Other branches use the live open-PR snapshot and exact folds from their
recognized PR plan or local batch record. A foreign PR counts if it contains
the parent and lacks the merge itself. A malformed snapshot refuses the push.
`plangraph fast-checks` checks this policy on `batch/*` before running the
suite. The hook and fast checks print `open_pr_merged expected (batch)` when
the incoming merges contain recorded open part heads and pass the check.
The checker accepts `--snapshot BASE HEAD OPEN_HEADS FOLDED_HEADS CWD` to
evaluate the same ancestry policy with files. An empty folded-heads or
working-directory argument uses no folded parts or the current directory.
The commit gate reports snapshot refusals alongside trailer violations.
Local spec-only changes run the changelog check used by the spec-only CI path.
Every local change that can leave a skill link dead also runs the
[skill-link check](ci-gate.md#pr-repository-guards), under the rule CI applies.
Workflow and gate edits add the bounded CI inventory and draft lane regressions
to the local plan as well as the pull request checks. The plan reads the checkout's
`GATE_PATHS` table and enables the early checks when the table cannot be read.

The exact destinations `refs/heads/beta` and `refs/heads/beta-2` require the
[land driver's candidate admission](landing-train.md#beta-push-admission).
A first push of a manifest-backed `land/train-*` candidate uses the existing
manifest check to stage it for CI. The hook passes the destination branch and
pushed SHA independently of the heads file. Direct callers can pass `--branch`
with any heads file or use the generated shared Git manifest.

Updates to beta or an existing same-repository PR with a failed Tests attempt
require the same head's [replay receipt](landing-train.md#replay-earlier-ci-failures).
The refusal names the attempt and failed jobs. The checker exposes
`pg_hook::pre_push::run_with_prior_ci` for the PR check.

Pushed-tree fixtures link the Rust checker directly. The full-hook fixture
uses the Cargo-built CLI and a local forge response.

## Pre-push branch delete check

For a delete-only push the hook asks `plangraph lane-cleanup delete-gate REMOTE REF SHA`
(`rust/plangraph-cli/src/land/lane_gate.rs`) and allows the delete only when that exits 0 and replies
the literal JSON `true`. Every failure of the gate process and every other reply refuse the push with
the normal message, which the refusal journal records. Without a restore record named by
`PLANGRAPH_LANE_DELETE_RECORD` the gate replies `false`. The gate allows a branch that
[may be deleted](lane-lifetime.md#classes) and is not protected by the site config, on a remote
marked `plangraph-lane-delete=app`, when the record holds that ref and SHA and
`refs/plangraph/restore/<sha>` pins the commit. The hook calls `plangraph` from `PATH`; the delete
door puts the directory of its own binary first and hands a relative `PLANGRAPH_SITE_CONFIG` on as an
absolute path.
