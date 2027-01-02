# Native writer progress admission (ROUND-CAP-AUTO-REPLAN, D-5964)

`pg-spawnd` tracks identified implement runs in its shared state directory. It
uses `card.batch_key` as the ledger key when supplied and the item key otherwise.
The item comes from `card.item_key`, `card.item`, or `PLANGRAPH_SPAWN_ITEM`,
with the first typed batch member as a fallback. Keep the same batch key across
fixes for different members. The batch ledger governs admission, and each
review verdict belongs to the member that was reviewed. This gate covers
native-spawner implement runs with an item identity.

Native Codex lane admission derives the writer roster from the launch card and
brief. If both lack an item, it refuses the launch even when the spawning process
has `PLANGRAPH_SPAWN_ITEM` set.
A local batch that takes its own claim records its revision from the live Keeper snapshot's
`updated_at` after verifying the claimant, epoch and lease in that snapshot.
For a run-bound grant, the launcher also verifies the acquiring run against
Keeper before saving the admission.
The admission records the epochs the launcher acquired and reserves time to return
them before its caller's deadline. A foreign placement refuses before acquiring a claim.
Cards that supply a legacy claim with a positive `claim_epochs` entry use the
existing lane guard and retain responsibility for their leases.
When a queued writer reaches the destination and CPU admission refuses it, the
child receipt carries the feeder launch's status path. The feeder follows the
queue's child run ID and can return the reserved start to the item.

The first batch launch defaults to `round_cause: initial` and holds the ledger
while it runs. Numbered fixes start at 1 and share one sequence across causes.
Subsequent cards default to `review_finding`. The other fix causes, `red_ci`,
`rebase_main`, and `fast_check`, require a nonnegative integer `failing_checks`.
For each prior fix, the progress count adds confirmed HIGH and MED findings
to the failing-check count from the following fix card. Admission uses the
incoming card for the latest fix, falling back to the prior fix's recorded
count and then the last observed count when evidence is omitted.
Numbered records persist their cause, check count, and replan level alongside
the round number, PR, verdict path, and progress counts.

## Review verdicts

Give review-driven fixes an absolute `round_verdict_file` output path and use
a stable `pr` URL when available. After reviewing a fix, write the verdict for its
returned writer run ID and recorded item. Here is an example.

```json
{
  "writer_run_id": "run-0123456789abcdef",
  "item_key": "plangraph:EXAMPLE",
  "pr": "https://forge.example/project/pull/1",
  "verdict": "REQUEST_CHANGES",
  "findings": [
    {"severity": "MED", "confirmed": true, "clear_fix": true,
     "text": "The complete confirmed finding, verbatim."}
  ]
}
```

Use `pr: null` for a fix without a PR. A batch can attach a PR after earlier
PR-less rounds. Each verdict must match its run, member, and recorded PR.
The orchestrator confirms findings, and admission counts only confirmed HIGH
and MED entries. The snapshot keeps LOW and unconfirmed findings verbatim as
well. Each finding needs nonempty text and a boolean `confirmed`. Use
`clear_fix: true` to mark a clear fix. An `ACCEPT` verdict requires zero
confirmed blockers and stops further review-driven fixes.

Native batch fixes require one class-search row in the writer status file for
each HIGH or MED finding (a P1 finding counts as HIGH and a P2 finding as
MED). Number the findings in review order, starting at
one. Use `CLASS HEAD/N | class | searched: files and symbols | none` or replace
`none` with the number of sibling fixes followed by `more fixed`. The fix
receipt stays incomplete if any row is missing, duplicate, or malformed.

A native writer admitted as a fix round has no verdict file: its first saved internal review counts as its own verdict and its later turns follow it, each counted once; without saved turns the verdict file is still required. A replan splits any slice whose file list would pass the Keeper's 2000-character note cap into consecutive slices, and refuses the plan with `replan_plan_invalid` when one path alone cannot fit.

Before the next writer starts, admission reads prior verdict files and saves
immutable `runs/<writer-run-id>/round-verdict.json` snapshots. Missing required
verdicts and invalid, oversized, or mismatched verdicts refuse admission.
Check-driven fixes may omit the verdict path and contribute zero review
blockers in that case.

## Admission and replanning

A lock per ledger covers admission through run-record creation. Overlapping
admission refuses with `round_admission_busy`, and an unfinished writer on the
ledger refuses with `round_in_flight`. Keep the ledger in one spawner state
directory. Admission counts numbered implement rounds and skips prompt-only
directories, dry runs, refusals, and voided attempts. Malformed existing
records refuse admission.

The coordinating session applies the [batch writer repair limit](../skills/batch-writer/SKILL.md#when-all-items-are-committed), while the native admission backstop in `rust/pg-spawnd/src/round_progress.rs` allows the first implementation and three repair rounds (`MAX_REPAIR_ROUNDS` in `rust/worker-core/src/fix_rounds.rs`, four reviews). A count must be
strictly below the earlier best to reset the miss streak. Round 1 counts as
a miss. Three consecutive misses trigger `no_progress`. From round 3 at the
initial level, a count above half the round-1 count triggers `slow_progress`.
The fourth repair round always refuses with `round_cap` and queues one replan; the batch brief (`ROUND_CAP`), the feeder start and the batch-step runner use the same constant, and a resume or a narrow fix never resets the count. A record saved under the earlier limit of eight that stands above three rounds stops at its next repair request the same way, and a saved run that meets the limit on an explicit resume keeps the stop and queues its replan before the resume is refused. An accepted head, or its bounded check-fix descendant, that waits for its push is published after the limit: that is a retry of the push, never a repair.
The stall reasons (`no_progress`, `slow_progress`) stay in the ledger for a stall job that an earlier worker already queued, but three rounds cannot stall before the fourth is refused, and a ledger at the cap, whatever limit it was saved under, refuses with `round_cap`: a delivered stall plan does not admit a further fix and `card.narrow_fix` changes nothing at the cap.

Reviews use the primary `file:line` citation of each HIGH finding to detect
churn. A pair of adjacent reviews churns when they cite a shared file. Two
consecutive churn pairs stop the lane with `high_file_churn`, which names the stop even when
`no_progress` or `round_cap` also applies, so the planner keeps the evidence of the repeated files. One batch and PR never holds more than one replan job: a pending stall job holds the batch, and the job of the limit is created under a lock that every starter and the worker share. Rounds without a review (`fast_check`, `push`) are skipped when pairing reviews. For a published
lane the terminal replan receives the three review rounds and defines the
slices before closing the original PR. An unpublished lane uses the existing
claim return and reports its findings to routing.

For a batch with a PR, a stall queues a replan under `replans/` by batch, PR,
and next level. The job uses the Keeper item for item details and the batch
ledger for review findings. It plans slices and reports them while keeping the
PR open. Admission refuses with `round_replan_pending` until the saved job has
a plan and an acknowledged report, even if a retry reports fewer failing
checks. The next admitted fix records the new level and starts its miss streak
there. Refusals leave a run record. Dry runs skip enqueueing.

Terminal PR replans are queued by the same batch ledger and PR, so one batch
has one terminal job per PR; the job keeps the triggering member as the Keeper
item for item text. They define slices under that parent item and close the PR
unmerged. Each slice carries explicit file metadata so the feeder can reserve
its write set and include those paths in the launch card. The replan job runs
the strongest available planning leg in a disposable worktree and supplies
the item text, counted files, confirmed findings and recorded failing-check
counts. The planner groups files by failing area, targets about 1,500 changed
lines per slice and puts shared test selection, execution or setup changes in
their own slices. The job rejects a plan with missing or duplicated files or a
shared test path mixed into another
slice. Lockfiles and generated files are excluded. An invalid response leaves
the job pending. Saved steps let retries skip completed work.
The report uses one delivery ID per job and reaches `sent` only after a
receiver receipt of the form `sent <id> seq=<n>`.

## Returns without a PR

A stop without a PR queues a return. Before reporting, the return binds to
`claim_epochs` from the original terminal initial run in the same ledger.
It uses a saved origin run ID when present, or a single eligible run that
ended by the queue time. A run with surviving processes still holds its lane
and cannot supply a return receipt. Missing or ambiguous receipts leave the
job pending. The settlement port passes the recorded epoch to Keeper's release
command and uses its existing authorization. For a run-bound claim, a
`forbidden`, `locked` or `bad_state` release triggers a live Keeper read.
The return stays pending when the read is unavailable, older than the saved
epoch or still shows the saved holder's claim.

Reports preserve the full text in the job and bound the delivery line by both
its character count and ASCII-escaped JSON byte size, leaving room under the
4,096-byte wire cap. A legacy saved line is retried as recorded. A definitive
size refusal lets the runner shorten it under the same delivery ID.

## Voided attempts

The spawner marks a failed attempt `round_void: true` when it never obtained a
PID or a bounded Git fingerprint proves HEAD, tracked diff, and untracked file
contents stayed unchanged. Voided attempts consume neither rounds nor progress
counts. Successful runs and failures with changed files remain in the ledger.
The spawner keeps Git config guard failures and treats missing fingerprints
conservatively. Use one writer per checkout so unrelated edits cannot obscure
the fingerprint.

Progress tests use isolated Rust Git fixtures so inherited hook repository
variables cannot redirect fixture commits into the pushing checkout.

A native Codex writer with an item identity takes the host admission lock
before its first turn. Its run record stores numbered `native_fix_rounds`
with the head, failure cause, blocker count and redacted failure output.
Admission reads them alongside standalone rounds. Failed checks and review
findings share the three-repair-round ceiling across sessions. A stall queues the
existing PR replan or PR-less return job.

Native submit and typed fleet writer briefs use the same host run and Keeper lane
checks. The fleet launch checks again before registering a new run.
Keeper-backed lane admission reads `show.work_exists.lanes` for each admitted key. A
Keeper lane held outside this checkout is a collision. The launch repository's
checked-out branch is ignored in that read. When `PG_URL` is set, an unavailable
or malformed answer refuses with `keeper_lanes_unknown`. An explicit
`lane_override_reason` on a native card or `lane_override` on typed fleet input
can override a reported collision after Keeper has answered for every key. Both
require a nonblank single-line reason. Native
admission writes an applied reason to the run record as `lane_override`, and so does
fleet admission; a reason that lifted nothing is not recorded. A claimed item is a
collision too, named by its claim holder, unless the card presents that epoch in
`claim_epochs`. With `PG_URL` unset, admission reports local-only mode: it checks
local run records and remote branches and claims nothing.

An unmerged remote branch also holds a key, with no override: the words of the key's
id stand in the branch name as one run (split on `/ - _ . :`, case ignored, remote
name left out). The refs are those of the last fetch, unmerged into `origin/main`.
The branch checked out in the launch repository and the card's `push_ref` branch are
the launch's own. Merge or delete the branch to free the key. Refs that cannot be
listed give no branch lanes.

### Claim before start

Lane checks bound Git branch reads to ten seconds per command or the remaining registration budget, whichever is shorter.
The launch computer checks [CPU headroom](placement-rules.md#cpu-headroom-at-writer-admission)
just before a fresh start. A CPU refusal ends the attempt and returns grants
acquired for that start.

For a batch launch, lane and Keeper admission precede the locked host capacity check and journaled start. The native writer
supervisor (manual resume included) and the fleet launch claim every key; the
Keeper's compare-and-set lets one of two starts win, on one host or two. The refusal
names the item, claiming login, epoch and lease. A concurrent batch claim without a run receipt says `run not known yet`.
An ordinary writer may start unclaimed when the Keeper cannot claim a key (not
open, unfinished dependencies, unknown). Batch admission refuses that start and returns
any grants the launcher already took. Any other refusal or an unreadable answer
refuses, override or not. A request that curl ends before it reads the header
counts as unanswered as well.

- A launcher that acquired a legacy claim passes `claim_epochs` (key to epoch) on the
  card, or releases the claim first. Its claim is used and never released here.
- A key added to a run by a scope addition starts on the launch parent's claim while
  the parent holds it. A newer live bound lease of the authorized parent can cover
  a stale saved epoch on that key. The guard leaves the parent's claim with the parent.
- To reuse an epoch saved in `lane-claim.json`, admission reads Keeper's current Show
  row. If Keeper names an acquiring run, the run ID must match and the saved epoch
  must still have a live lease. An explicit null or invalid `claim_run_id` on a
  claimed or in-review item refuses admission. The ordinary claim request lacks
  run identity, so a lapsed bound claim also refuses before release or acquisition.
  When Show omits the binding, a resume can give back its own lapsed legacy claim
  and claim anew. A lapsed claim of a launcher or parent refuses like any other.
- A failed claim admission rolls back newly acquired grants and preserves healthy
  saved claims. After admission succeeds, a failed launch or a run that ends releases
  the claims the guard took. A stopped native writer keeps them for its resume
  (`lane-claim.json` beside the run record).
  A crashed launch leaves them to the lease, and so does a fleet launch whose command
  succeeded, unless its background job's stop was acknowledged. That holds even when the
  launcher cannot print that command's output.
- A refused `writer-resume` leaves the run's `cwd` as it was.
- `plangraph claim-heartbeat` renews claims that have a live run
  ([claim heartbeat](keeper-operations.md#claim-heartbeat)).
- Batch claims that the launcher takes itself require an l1 or worker login, or the
  spawner login when the Keeper setting `spawner_claims_enabled` is on. The batch
  watcher renews and returns spawner claims using the acquiring run ID from the
  admission. A resumed batch can acquire a fresh epoch after the previous lease
  was returned or reaped.
Local admission and round-progress fixtures use an explicit local-only policy.
The lane-admission CLI and MCP fixtures use isolated checkouts with a pinned
`origin/main`, as does the return-plan test that checks admission before and
after the last survivor exits. The Keeper cases cover configured responses
separately, including when Keeper returns the current checkout's own lane.

A run that stops at the repair limit owes one replan, kept in its record as `replan_state`:
`wanted`, `filed`, `failed` (reason, attempts) or `impossible`. One pure function, `replan_state::next`,
decides the state, whether to try the enqueue and what the claim does; `settle_round_stop` is the one
function that applies it. It re-reads `record.json` under the record lock and writes back only the
replan fields, never the status, end time or exit code. The claim is held while the replan is
wanted or failing below 5 attempts and one hour from the first wish, goes over to the replan job
once it is filed, and is released with an incident on the items when the replan is impossible or
the limit is reached. A failed enqueue ends the review with "review ended, replan not filed yet".
