# Batch writer procedures

## Pre-commit checks

Apply `cargo fmt` and run the seconds-fast checks and changed tests. Build and test only
the touched crates (`-p <crate>`) using the inherited Cargo target. Never set
`CARGO_TARGET_DIR` or `--target-dir`.

Before you report done, commit and run `plangraph ci writer-gates --base origin/main`
(see the [writer gates](../../../docs/ci-gate.md#writer-gates)).

For a fails-at-base note, quote the replay command, full base SHA, failing pytest node IDs
and the scrubbed fast-check output. Use a `Fails-at-Base: <base-sha> <pytest-node-id>`
trailer for each claimed failure unless the Run values say otherwise.

The `pg-policy` repository configuration tests verify that this procedure
defines the fails-at-base trailer once and permits Run values to override it.
The tests also check that Claude's enabled MCP servers have definitions in
`.mcp.json` and that each Python port inventory row points to an existing Rust
implementation and Rust test. They refuse an MCP spawner tool name in any skill:
a skill names the `tools/plangraph-spawn` commands.

## Pull request conflict resolution

Resolve conflicts on the affected pull request branch. Take the union of both sides for
`.docs-map`. For code resolutions, run the affected checks from the brief and record
`Class-Search: <pattern> -> <n> hits, <m> changed` in the resolution commit body.
A merge of main into your lane that resolves a conflict in `.github/workflows/*` or another gate file needs
the item's `Gate-Edit: <D-id>` trailer in the merge message, or the pre-push gate refuses it. D-7658 is valid only when the exact-head vote lists every edited gate path and every removed test and says "no check became weaker"; else a third family decides, never a session.

## Scripted stamp and per-round push

In step 7, run the supplied FAST_CHECKS command exactly on WORKTREE. For example,
`plangraph fast-checks --owned-worktree --base BASE` runs affected tests and lints and stamps
the exact head. Read the exit code and stamp (`head`, `result`, one `check` line per check).
Never infer the result from a log tail. Read the `affected_tests.py --run`
summary `AFFECTED rc=<n> batches=<k> failed=<m>`. Fix, commit and rerun until green.

Use the local batch branch assigned by the launcher (`codex/batch-<topic>` for attended batches).
The brief's `PUSH:` line supplies the remote destination. The generated scripted command targets
`refs/heads/lane/<NAME>` and sends the exact head and its designated receipt ref (one parentless
receipt commit) in one atomic push. Run the supplied command verbatim once on the green head.
If the command conflicts with a separately stated remote destination in the brief, return the head
and report the mismatch. The local branch name can differ from the remote destination.
For a `lane/*` ref the pre-push hook runs the public scrub, the commit gate and the receipt
gate only (seconds, no test, no worktree); it refuses a head whose green receipt is not in
the same push, with no bypass. Without a `PUSH:` line the orchestrator or the host pushes.

## Command limits and reruns

- Never write a wait loop (`until [ -f ... ]`, `while pgrep ...`, `sleep` polling, a monitor on
  a file). Every test, build and check command runs in the foreground under a hard limit
  (`timeout 540 <command>`); one that needs longer is split by crate or test file. Only a
  command that cannot be split starts once in the background as `timeout 1200 <command>;
  echo rc=$?`, and you wait for the harness notification. A command that hits its limit is
  ended: write `LESSON <command> hit its limit` and go on with a narrower one.
- Never run a test selection again that already passed, unless the code under it changed.
  The one exception is scripted FAST_CHECKS in step 7 (the stamp command): it runs once per round on
  the committed head and writes the stamp for that exact head, also when a pre-commit run
  chose the same tests.

## Fix round

The driver resumed you with the review findings (a fix-round file, or the findings in the
resume message of a native run).

1. Only when a fix-round file names a pushed head: clean worktree, `git fetch origin <lane>`,
   check that `git rev-parse FETCH_HEAD` is exactly the head the file names (on a mismatch
   write `BLOCKED fix-round head mismatch <fetched> <named>` and end), then `git reset --hard
   FETCH_HEAD`. This is the one reset this text allows; your earlier commits are in that
   head. A native run keeps its head and resets nothing.
2. Fix every HIGH and MED finding in new commits with a test that fails without the fix, or
   refute it with a named test that shows it does not hold: an existing test when one already
   shows it, a new committed test only where coverage is missing. When every finding is
   refuted by existing tests and nothing is to commit, write `REFUTED <finding> <test>` per
   finding to STATUS_FILE. When REVIEW_CMD is yours to run, run it once more on the unchanged
   head with `REVIEW_PREV=<the previous review file>` and your `refuted:` lines in the review
   notes (the driver script alone reads the existing verdict and stops without a new
   review). When the driver owns the review, write `BLOCKED refutation-only` and end: the
   orchestrator starts the review of that head from your lines. A native run knows no review
   of an unchanged head: its driver resumes you, you answer each resume with the same lines
   and no edit, the run ends as `no_commit`, and the orchestrator starts the review of that
   head by hand from your status lines. A finding that names the orchestrator as the supplier
   of missing evidence gets `BLOCKED evidence <finding>: orchestrator` and no commit; fix the
   others. A line tagged NEW-REQ or PROCESS is not yours to fix unless the findings say so.
3. For every finding search its class once through your whole diff (the same defect in a
   sibling function, a second path, another test) and fix what you find; write one line
   `CLASS <finding> | <class> | searched: <files and symbols> | <n more fixed or none>`.
4. Run the seconds-fast checks, the tests the findings name and the tests of the files you
   touched. Follow the main skill's fix-round stamp rule. Write STATUS_FILE as in "End", with
   one line per finding: `FIXED <finding> <sha>`,
   `REFUTED <finding> <test>` or `BLOCKED evidence <finding>: orchestrator`. A round with a
   BLOCKED evidence line is not accepted on that head: the orchestrator supplies the evidence
   and has the same head reviewed again; you change nothing for that finding meanwhile.
