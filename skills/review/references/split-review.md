# Reviewing one part of a split head

Review the patch supplied for your part under the requesting driver's format.
For native parts, give `VERDICT: ACCEPT` or `VERDICT: REQUEST_CHANGES`.

## Your part

- The prompt names your part: its files, usually its diff as a file. Read that diff whole, first and once.
- Report only defects that a changed line of your part causes or leaves open. Leave the other parts to their
  seats; the prompt lists them.
- Follow every changed public function, record field, configuration key, command name and file format out of your
  part: search for its callers and readers, also in unchanged files. A caller that no longer fits is your finding.
  You need not read the rest of that file.
- The seat of the `integration` part does only that, for the whole head: each listed edge, both ends. It reports
  nothing inside a part.
- Item criteria you cannot see from your part are not a finding. Name them in one line: `NOT IN MY PART: <criteria>`.
- For a guard, gate or parser, try the other spellings of the same input (option clusters, redirects, quoting,
  wrappers, empty, very long). That is where the parts found holes.

## Be fast

- Answers slow down from 5 seconds to 2 minutes once you have read about 150,000 tokens. Stay under 100,000:
  search first, read the range of lines you need, never a whole long file, nothing twice.
- Put several reads and searches into one turn.
- Done means: every changed line of your part is read, every caller question is answered, every finding is checked.
  No turn limit: reviews that found a HIGH took 75 turns in the middle. Then stop; do not look for more work.

## When a tool is refused

- The shell takes one plain command: no pipe, no `&&`, no redirection (`git show`, `git diff`, `git log`).
  A refusal is about that command, not about the shell: write it plainer, or use read and search tools.
- If the patch stays unreadable, give `PROCESS no diff: could not read the diff - <refusal>`
  and the required negative footer only. The orchestrator re-seats the part and charges no code finding.

In force when item G4 lands. Verify delivery of the patch and brief. Return
`input_missing` for absent input. Keep the join pending while any required seat runs.
In force when item A7 lands. Treat a route failure as typed deferral and leave the head unreviewed.

## For the orchestrator

- Let the deployed `plangraph review` planner split and join. Never cut parts by hand.
  Run the seats side by side, one per required family per scope. Use the tighter leg limits
  within 400 changed lines, 12 files and 262144 patch bytes. Check the actual manifest and reuse receipts.
- Verify coverage of every part and integration scope, the joined receipt and the final verdict
  from the requesting driver, including the native recheck when applicable. Keep a negative
  blocking when another seat is missing. Check every HIGH against the code and send the writer
  one consolidated list of findings.
- Retain the original patches, criteria, evidence and votes. Check available reuse before dispatch.
  Native reuse requires a compatible prior round, base, scope and digests. Expect a fresh
  integration review. Use the CLI manifest and receipts to determine what needs review.

Until T2 is enforced, require both independent non-writer family slots to pass every part
and integration scope. One part never approves a head. A repair still requires two proven
outside families.

In force when item T2 lands. Verify the protected-base tier requirements per scope.

In force when item L1 lands. Carry accepted votes across growth, regrouping and base changes
only with matching nonempty patch, dependency and criteria digests. Recheck current coverage
separately. Review fix deltas with full part context. Recheck changed dependencies and always
review fresh integration scopes. Dispatch zero seats for sufficient unchanged coverage.
