# Batch writer procedures

## Merge writer

Verify the assigned checkout and the ordered, full commit SHAs in the brief.
Create one merge commit per head, in the listed order, with `git merge --no-ff --no-commit`
on each named SHA followed by the required checks and commit. Resolve conflicts to preserve
both behaviours and take the union of both sides of `.docs-map`. If preserving both
behaviours needs an operator decision, report the head and the conflicting requirements.
If a head is already an ancestor, report it as already merged. Never replace or rewrite it.
Use the brief's trailers and record each resulting merge SHA in the run status.

## Writer-owned review

8. Write the review prompt file: the item keys with their Done-when lines, the skipped
   items with their reasons, the range BASE..HEAD. From round 2 on add the previously
   reviewed head and every earlier finding with what you did: `fixed in <sha>` or
   `refuted: <evidence>`. Do not copy the review skill into it; REVIEW_CMD adds it.
9. Run this step only when REVIEW_CMD is a command line.
   Run REVIEW_CMD exactly as the Run values spell it, on the exact head, and wait for it
   up to its stated wait. From round 2 on set `REVIEW_PREV=<the previous review file>`
   so the same reviewer session is resumed where the leg can. REVIEW_CMD chooses a
   reviewer of another family; never review your own work and never choose a leg
   yourself. If it refuses for a missing stamp, go back to step 7. If it reports that no
   leg answered or that the verdict was weak, run it again at once, at most 2 more
   times; then write `BLOCKED review <its last line>` and end.

## Train resolver

A train resolver brief
must name `python3 tools/affected_tests.py --base <range-base> --head HEAD --local --files-only --run -n 2`
for local tests and `python3 tools/preflight.py --base <range-base> --head HEAD --lane` for the
push checks. Full-tree pytest runs in CI. The brief must require `Dropped-Part: <key>` for each removed key and `This reverts commit <sha>`
in the body for the reverted commit. Drop commits carry no `Plan-Item` trailers.
The resolver brief must require both `Writer: <writer identity>` and
`Harness: <harness>` on every resolve and drop commit.
The resolver brief also requires a `Class-Search: <pattern> -> <n> hits, <m> changed` line
in every resolution commit body.
A merge of main into
your lane that resolves a conflict in `.github/workflows/*` or another gate file needs
the item's `Gate-Edit: D-id` trailer in the merge message, or the pre-push gate refuses it.

## Base failures

For a fails-at-base note, quote the replay command, full base SHA, failing
pytest node IDs and output from the scrubbed fast-check environment. Add a
`Fails-at-Base: <base-sha> <pytest-node-id>` trailer for each claimed failure
unless the Run values say otherwise.

## Review prompt

Write the item keys with their Done-when lines, the skipped items with their reasons, and
the range BASE..HEAD. From round 2 on add the previously reviewed head and each earlier
finding with what you did: `fixed in <sha>` or `refuted: <evidence>`. REVIEW_CMD adds the
review skill to the prompt.

## Per-round push

Run the stamp and push once per round in step 7.
When the Run values carry a `PUSH:` line, the PUSH command is run exactly as
printed: one atomic push of `lane/<NAME>` and its designated receipt ref (one parentless receipt commit), no pull request.
For a `lane/*` ref the pre-push hook runs the public scrub, the commit gate and the receipt
gate only (seconds, no test, no worktree); it refuses a head whose green receipt is not in
the same push, with no bypass. Without a `PUSH:` line the orchestrator or the host pushes.

## Command limits and reruns

For a fails-at-base note, quote the replay command, full base SHA, failing
pytest node IDs and output from the scrubbed fast-check environment. Add a
`Fails-at-Base: <base-sha> <pytest-node-id>` trailer for each claimed failure.

- Never write a wait loop (`until [ -f ... ]`, `while pgrep ...`, `sleep` polling, a monitor on
  a file). Every test, build and check command runs in the foreground under a hard limit
  (`timeout 540 <command>`); one that needs longer is split by crate or test file. Only a
  command that cannot be split starts once in the background as `timeout 1200 <command>;
  echo rc=$?`, and you wait for the harness notification. A command that hits its limit is
  ended: write `LESSON <command> hit its limit` and go on with a narrower one.
- Never run a test selection again that already passed, unless the code under it changed.
  The one exception is FAST_CHECKS in step 7 (the stamp command): it runs once per round on
  the committed head and writes the stamp for that exact head, also when a pre-commit run
  chose the same tests.

## Fails-at-base

Quote the replay command, full base SHA, failing pytest node IDs and output from
the scrubbed fast-check environment. Add a `Fails-at-Base: <base-sha> <pytest-node-id>`
trailer for each claimed failure.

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
   touched. Follow the main skill's fix-round stamp rule and run the one push only when the
   Run values carry a `PUSH:` line. Write STATUS_FILE as in "End", with one line per finding: `FIXED <finding> <sha>`,
   `REFUTED <finding> <test>` or `BLOCKED evidence <finding>: orchestrator`. A round with a
   BLOCKED evidence line is not accepted on that head: the orchestrator supplies the evidence
   and has the same head reviewed again; you change nothing for that finding meanwhile.
