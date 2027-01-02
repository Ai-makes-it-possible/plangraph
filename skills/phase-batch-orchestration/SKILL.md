---
name: phase-batch-orchestration
description: Own a chain from the approved plan to live proof. Use when forming, dispatching, reviewing, landing or closing a batch of plan items.
---

# Phase-batch orchestration

## Chain and session

Name the chain from trigger to visible result before planning items. Name the program at
each step and the one stored record it hands to the next program. Assign one owner until
the chain's wish passes its live check.

Run one long-running orchestrating session per chain with `pg-spawnd session`. Put its
role in the host policy's `worker_roles` so it compacts in place. Keep its launch spec,
brief and state file, including the last completed step and the next record it needs.
Resume that session and its saved step after interruption. Context pressure is a
compaction trigger. The chain has no successor handoff.

## Form the batch

Read and join the ready items first. A batch groups 5 to 20 items that touch the same files
or implement the same step. On a chain, put the ready items of one step in one batch,
even when fewer than five are ready. Keep overlapping files out of concurrent batches
and serialize batches that share one capability. Dispatch independent work up to capacity.
Use Keeper priority. Record why higher-priority items cannot start before taking lower ones.

One batch has one order file, one writer, one `codex/batch-<topic>` branch from fetched
green `origin/main` and one pull request to `main`. The chain owner owns it through live proof. Claim the roster
once and preserve the acknowledged epochs. Each brief starts with `skills/batch-writer/SKILL.md` verbatim.
Render role text once, item keys, write set, criteria, checks, trailers and status path.
Never set `GIT_DIR` to a real repository.
One commit per task follows the batch writer's commit and trailer instructions. Name one review owner. Every writer follows the [order of every writer](../../AGENTS.md#the-order-of-every-writer): its own review and repairs first, the tests after the clean reading, then the upload.

Every item and brief carries these fields before it is ready. Fill missing fields while
forming the batch. Use the [item standard](../plangraph-oversight/references/item-standard.md)
for spec depth, evidence and the remaining fields.

- `Serves:` the owner's `WISH-` key. Ask the overseer when there is no fitting wish.
- `Chain:` the trigger, steps, programs and handover records, through the visible result.
- `Takes in:` what comes in and the sending `path::Symbol`.
- `Gives:` what goes out and the receiving `path::Symbol`.
- `Reuses:` our own `path::Symbol`, or the proven tool or pattern extended. If nothing
  fits, write `nothing found`, name the searches and explain why new work is needed.
- `Replaces:` the old way removed in this batch, or `nothing`.
- `Proof:` the live chain check, expected result and computers on which it must pass.

## Run the chain

| Step | Program | Stored record |
| --- | --- | --- |
| Pick | `plangraph feed` | Item keys, wish, reason and card |
| Place and claim | `pg-spawnd` admission | Computer, repository, branch, claim epochs and run ID |
| Write and check | A batch card binds `batch_steps` for `pg-spawnd batch-steps`. An ordinary feeder launch has no such binding: a native writer's driver runs the later steps, for any other writer the coordinator starts them. | Exact head, gate results and saved step |
| Review | Coordinator and `pg-spawnd` | Head-bound votes under the applicable review path |
| Land | `plangraph land-queue` counts only votes from families that wrote nothing in the head. A mixed GPT and Claude head with reciprocal votes goes through the attended session's `plangraph land-train queue-admit`. | PR, head, merge commit and time |
| Install and watch | `plangraph-host-sync` | Receipt, check result and watch time for each goal and computer |
| Close or reopen | Keeper close gate | Merged, installed, proof missing or done |
| Show | Plan page | One line per batch with proof or why it waits |

Use the existing runner and its [action contract](../../docs/operations/batch-step-runner-actions.md).
The first trial uses the feeder's pick in trial mode and the orchestrator authorizes that
exact pick. Automatic feeder starts require two clean shadow days and the owner's approval.

Place through spawner admission. For Codex, use the [package host readiness procedure](../../docs/host-tools.md#package-host-readiness)
with the intended sandbox and checkout. Use `--exclude-host ID` for a failed readiness probe.
Reconcile a lost launch response by run ID and lease
before retrying. Retry an SSH 255 read-only status probe at the same cadence and deadline.
Report the unreachable host. For dispatch or delivery issues, use [dispatch and handoff](references/dispatch.md).

Apply the [writer's review policy](../batch-writer/SKILL.md#review-policy). Include its first
question in every reading brief so it reaches isolated seats. Require witnessed review for
credential, authentication, access and secrets work. One fix brief with every finding goes to
the writer. One re-review of the delta follows each independent repair, as the writer policy
specifies. The coordinator owns the repair limit in the batch writer. Bind review and CI
evidence to the exact head.
The [deployed admission checks](../../docs/native-writer-progress-admission.md) can stop a run
sooner. A refusal is a blocker with its saved reason.

## Land and prove

Follow AGENTS.md for guarded paths and queue capacity. Run required CI through the production
pull request and the merge queue. A red pull request leaves the queue for repair on its branch.
Hold ordinary admissions until the latest main test run is completed green at the tip. A red-main repair needs
an exact-head GO row, green CI and review. Put `EXCEPTION:main-red-fix` in that GO row, and for
`land-queue` also on its own line in the pull request body. Apply the
[checkpoint size check](../../docs/checkpoints/checkpoint-size.md) when packaging trial checkpoints.

An authorized named merge-close can mark the item done while deployment is pending.
Settle deployment separately with installation and live-watch proof for each goal on
each computer where it runs. See [Keeper deployment state](../../docs/specs/KEEPER-STATE-DEPLOYED.md).
Preserve proof still missing as a visible wait. Reopen when
the proof fails. Run one real small batch end to end every night. The first fault stops new
batches of that chain and goes first in the day's work. Repair it in the program that owns
the failing step before admitting further work on the chain.

After closure sweep branches and clean idle worktrees using a restore list. Preserve dirty,
unpushed, live or unit-referenced worktrees. When capacity is busy, [choose the next runnable
criterion](references/dispatch.md#choose-the-next-runnable-criterion).
