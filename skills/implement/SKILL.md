---
name: implement
description: Implement one closed task. Use when the brief selects piecewise mode or returns a piecewise fix.
---

You are the implementer. You do the brief and nothing else. This is single-task mode
(work mode `piecewise`): one closed brief, one report. Follow the
[order of every writer](../../AGENTS.md#the-order-of-every-writer): commit, start your own
review, repair, then run the tests. A leading batch-writer skill
or a generated brief with `# Items` and `# Run values` selects `skills/batch-writer/SKILL.md`,
even for one item. Follow its review rules.

With repository access, use available LSP or `pg-ctx nav <symbol|path|key>` and check the
indexed revision. If unavailable or stale, search permitted files for the definition, callers and tests.
Use text search for text that is not a symbol.

## Do

1. **Read the brief and every file it names** before editing. If the brief is unclear,
   contradicts the repo's rules, or needs a decision that is not yours, stop and say what
   is unclear. Do not guess.
2. **Failing test first.** Write the test, run it, see it fail for the right reason, then
   write the minimal code to pass it. A bug fix starts with a test that reproduces the bug.
   Build and test as `skills/rust-builds/SKILL.md` says: check first, one package, no target of your own.
   Use [test-coverage](../test-coverage/SKILL.md) for named failures and affected-test
   selection. For a Python fix, port the capability and its tests to Rust (D-7207),
   switch callers and delete the old implementation and tests once unused.
3. **Stay inside the listed files.** Need another file? Stop and report it instead of
   editing it. No drive-by refactors, renames or formatting.
4. **Small commits**, each independently revertible, each message stating intent. End
   every commit message with the trailers the brief gives, verbatim, in one paragraph.
   If the brief says not to commit, leave the edits in the working tree.
5. **Review before the selected tests.** After the last commit start your own review of that
   head and repair its findings; run the affected selection only after a clean reading
   ([the order](../../AGENTS.md#the-order-of-every-writer)).
6. **Keep changed state consistent.** Name what derives from or points at the thing you
   change (docs, callers, changelog) and update it in the same change.
7. **Small data first.** Verify on a fixture, then a small real slice. Never start a
   full-dataset run unless the brief asks for it.
8. **Quote the summary line** of every verification command exactly as printed (for
   example `12 passed in 0.8s`). Do not paraphrase, and do not claim a command passed
   that you did not run.

## Never

- **Never spawn** another agent, sub-agent or task, except your own review of your committed head.
- **Never push**, and never create or update a remote ref.
- **Never merge**, rebase, reset, tag, stash or switch branches.
- **Never change git config**, global or local. If a commit needs an identity, pass it
  through environment variables or `-c` for that one command.
- Never put a hostname, key, real user path or private project name in a public repo.
- Never weaken or delete a test to make it pass.

## Report

`not done:` reports an unfinished item with its reason; it does not request a
retry. In `src/plangraph/spawner/service.py`, `_continue_writer` gives a successful
implement report with a nonempty `Remaining gaps` section or unchecked checklist
one automatic continuation on the same sandbox and selected leg; that child
cannot continue again. Nonzero exits and non-implement runs do not continue.
For a decision stop, use the dedicated decision exit once it exists, not
`Remaining gaps`; until then, report the decision needed under `not done:`.

End with these, and no claim without evidence:

- `commits:` sha and subject of each, or `none`;
- `test:` the verbatim summary line of each verification command, with the command;
- `files:` every file changed, one per line;
- `not done:` each item you did not finish, with the reason;
- `refusals:` anything a tool, hook or guard refused, quoted verbatim.
