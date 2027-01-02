# Batch

Follow [phase-batch orchestration](../../phase-batch-orchestration/SKILL.md), the [batch writer](../../batch-writer/SKILL.md) and the D-7786 model fallback in AGENTS.md.

R-batch-01: Form and assign the batch under phase-batch orchestration.
  (why: the chain step determines the roster; source: skills/phase-batch-orchestration/SKILL.md)
R-batch-02: Render the brief and run values from the batch-writer skill.
  (why: fixed fields let the driver check completion; source: skills/batch-writer/SKILL.md)
R-batch-03: Use the batch-writer gates.
  (why: check the candidate before accepting it; source: skills/batch-writer/SKILL.md)
R-batch-04: Follow the [batch-writer repair limit](../../batch-writer/SKILL.md#when-all-items-are-committed).
  (why: the coordinator owns the repair limit; source: skills/batch-writer/SKILL.md)
R-batch-05: Use `plangraph review` for the review of a new head.
  `plangraph land-train review-queued` only repeats the counted review of an accepted, queued head whose review stopped counting.
  (why: the repeat needs the ticket of a queued head; source: rust/plangraph-cli/src/land/review_retry.rs)
R-batch-06: Use the review skill's exact-head verdict format.
  (why: bind review evidence to the head it covers; source: skills/review/SKILL.md)
R-batch-07: Admit runs only with at least 5 GB free on `/` on every host; stop running writers at 2 GB free, with no percentage threshold.
  Share one Cargo dependency cache per host; each concurrent run gets its own target for its final binaries.
  The run removes its target at its end; the disk guard deletes idle ones.
  (why: full disks, and shared binaries failed parallel tests; source: D-5946, plangraph:LE-WORKTREE-CARGO-TARGET-FILLS-DISK)
R-batch-08: Place writers through spawner host admission and overflow using free RAM and disk.
  (why: a local launch left a free host idle; source: routing DECISIONS 7.1, plangraph:LE-PLAN-ORDER-WRITERS-BYPASS-HOST-PLACEMENT)
R-batch-09: Land with the phase-batch orchestration skill.
  (why: one owner keeps the chain's evidence; source: skills/phase-batch-orchestration/SKILL.md)
R-batch-10: Bind keeper close evidence to the PR, full head sha, each part's keeper-bound review run and CI result. Keep the rule 3.17 block where a GO row requires it.
  Its exact format is `PLAN <keeper key> conforms=yes|no deviations=<text|none>`; `conforms=no` requires stated deviations.
  Follow AGENTS.md for planned additions to guarded lists. Gate/workflow edits (GATE_PATHS in tools/ci_commit_gate.py) carry D-7658 in the Gate-Edit trailer only when the vote
  on the exact head lists every edited GATE_PATHS path and every removed test and says "no check became weaker";
  else a second vote of a third family on the same exact head, with the same full list, decides, never a session.
  The owner's decision D-7658 is the grant itself; the vote is its evidence. The same holds for a merge that resolves a conflict in a gate path.
  (why: routing compares one patch per GO; source: plangraph:BATCH-PORT-GO-REQ, docs/ci-gate.md)
R-batch-11: Record every incident or workaround in the same beat: every session, router included, sends plan-order one line `LESSON <what> <evidence>`.
  plan-order attaches it to an existing LE item or defines a new one, names its writer run and starts the fix.
  (why: unrecorded lessons repeat; one converter keeps one item per root cause; source: routing DECISIONS 2.12 D-5852, 3.56 (2) D-6357)
R-batch-12: Verify live proof and clean idle worktrees under phase-batch orchestration.
  (why: the recorded proof governs close; source: skills/phase-batch-orchestration/SKILL.md)

R-batch-16: Facts first: the brief carries the measured cause, the done criteria and the files; an unknown cause gets a short research run before the writer, never inside it.
  (why: writers that researched causes themselves spent most of their tokens on it; source: 2026-12-05 Opus package runs, measured briefs)
R-batch-17: Use the batch-writer review policy for prior coverage and deltas.
  (why: unchanged reviewed blobs retain coverage; source: skills/batch-writer/SKILL.md)
R-batch-18: Quote writer gate summaries and run the required landing CI, after the clean reading of the head (AGENTS.md#the-order-of-every-writer).
  (why: receipts carry exact gate results; source: skills/batch-writer/SKILL.md, skills/phase-batch-orchestration/SKILL.md)
R-batch-19: Route writers and seats by measured success (share of runs ending with a commit and passing tests, per leg), not price; no hand pins, and a pin keeps the route's fallthrough.
  (why: 70% of runs were pinned; pinned writers died silently on a 429; source: plangraph PR #1359, route-shadow report)
R-batch-20: A broken tool is the first priority: it gets an owner in the same pass and the briefs carry the workaround; every run's end reaches the session that spawned it.
  (why: a broken wait and an unread inbox cost 9 hours; source: plangraph PRs #1355, spawner parent-inbox)
R-batch-21: Use phase-batch orchestration for claims, queue and closure.
  (why: keeper proof follows the chain; source: skills/phase-batch-orchestration/SKILL.md)

## Port to code

Keys below are in the `plangraph:` namespace. Work-mode ports are dependencies of
plangraph:WORK-MODE-SETTING; R-batch-11 uses the cross-cutting LESSON-TO-GATE item.
Rule 2.12 places incident-specific LE items under LESSONS-ENFORCE. These are implementation targets, not claims that the gates
already ship. When a port lands and enforces the rule, replace its procedure with a code pointer.

| Rules | Keeper item / existing code |
| --- | --- |
| R-batch-01..04, 06 | BATCH-PORT-WRITER-DRIVER (native-codex runs: `rust/pg-spawnd/src/native_writer.rs`), LE-BATCH-DRIVER-SINGLE-AGENT |
| R-batch-05 | REVIEW-CMD, ROUTE-ORDER-D6310, MIMO-BATCH-CAPACITY-D6357 |
| R-batch-07 | LE-WORKTREE-CARGO-TARGET-FILLS-DISK, HOSTS-RUST-S5-DISK-HYGIENE |
| R-batch-08 | LE-PLAN-ORDER-WRITERS-BYPASS-HOST-PLACEMENT |
| R-batch-09 | AGENTS.md, Branches and landing |
| R-batch-10 | BATCH-PORT-GO-REQ |
| R-batch-11 | LESSON-TO-GATE (cross-cutting) |
| R-batch-12 | MERGED-WORKTREE-BRANCH-SWEEP, LE-CLOSE-MERGED-AFTER-BATCH-MERGE |
| R-batch-16, 17 | EVIDENCE-SURVIVES-CLEAN-REBASE, plangraph PR #1349 (review admission) |
| R-batch-18 | WRITERS-COMPILE-AND-TEST-BEFORE-REPORT, AUTO-REVIEW-ON-WRITER-COMMIT |
| R-batch-19 | ROUTE-BY-MEASURED-SUCCESS, plangraph PR #1359 (pin fallthrough, route-shadow) |
| R-batch-20 | spawner parent-inbox delivery, CI-WAIT-RETURNS-WHEN-CI-ENDS |
| R-batch-21 | AGENTS.md, Branches and landing, plangraph PR #1355 (land-train finish) |

R-batch-13: Use phase-batch orchestration for the red-main hold and its repair exception. Trial runner
  variables on a non-main branch with a full green workflow_dispatch run first,
  and record that run, head and labels in the D-row before switching runners.
  See docs/ci-parallel.md for the runner trial procedure.
  (why: a red main tip hides each new batch's regressions; source: plangraph:LAND-FREEZE-ON-RED-MAIN, docs/ci-parallel.md)

R-batch-14: Every writer commit fixing or implementing keeper items carries one
  `Plan-Item` trailer per fixed key, even within a larger item. Warn on named keys
  missing from commits with `ci_commit_gate.py check --base BASE --head HEAD
  --item-text PART.txt`; CI reads the PR title/body from the GitHub event.
  Coverage policy: `rust/pg-policy/src/plan_items.rs`, called by `tools/ci_commit_gate.py`.
  (why: parent-only trailers prevent close-merged proof; source: D-6054)
R-batch-15: Preview `pg close-merged KEY GO-D-ID` without `--apply` before reporting an item DONE.
  An item without a `Live:` clause may close with a valid `no deploy needed:` declaration or a docs-only landed diff.
  Other items need live proof. Require a proposed transition to done and report the key and exact reason on refusal.
  (why: merged fixes need verifiable keeper evidence; source: D-6054)
