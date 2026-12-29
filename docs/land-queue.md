# Land queue

`plangraph land-queue tick` evaluates open pull requests under the landing rule (D-7658)
and sends the selected eligible heads to the GitHub merge queue. A user timer on the keeper host starts it each minute; no session
and no script does this work. The tick never removes a queue entry and never reruns a run. It
cancels only [runs nobody needs](#runs-nobody-needs).

## Land queue tick

For a batch head with `chain/vote.json`, the queue reads the writer's exact-head
receipt and resolves each served model to check its family against the head's writers.
Repository names match regardless of case. Batch seats enter the tally through the
writer's receipt only for that writer's handed-over PR and head. The queue includes independent reviews
of that exact head in the same tally, and any open HIGH from a counted family
blocks entry. Empty HIGH tallies supply zero findings, and a HIGH named in a
sentence or table counts. A waiting receipt supplies no passing vote. An unreadable or
mismatched receipt makes that candidate unreadable.
Older receipts that lack the writer-family binding remain readable as chain
records. The queue requires that binding for review evidence.

Without `PG_LAND_QUEUE_MODE=act`, the shadow tick reports its decisions to standard
output and appends them to `shadow.jsonl`. It uses the shared `tick.lock`.
Both modes can update the local Git checkout when fetching main or missing
pull request heads. Live ticks own `last.json`, refusal history, queue and handover receipts.
Configure the act scope
and the unit's queue token using `deploy/systemd/land-queue.env.example`.
In act mode the tick can also renew the runner pool. See
[merge-queue runner pool settings](operations/ci-runners.md#merge-queue-canary-and-pool)
for the optional publisher settings in that environment file.

Pull requests are judged oldest number first; [the order file](#order-and-pace) can put some
ahead. A head is queued when none of these refusals holds; a pull request lists all that hold.

| Refusal | Rule |
|---|---|
| `draft` | The pull request is a draft. |
| `parked` | It has the label `parked`. |
| `base` | Its base branch is not `main`. |
| `no-item` | It names no plan item, or a named key is not in the Keeper. Keys come from the commit trailers `Plan-Item:` and `Plan-Item-Part:`, else from those lines in the body. |
| `no-vote` | No review of a family outside the writer families on exactly this head has 0 HIGH findings. A `REQUEST_CHANGES` answer counts only when it names its findings and none is HIGH. |
| `missing-handover` | A batch vote is present and the writer has yet to save the handover for this exact PR and head. |
| `high` | A review of an outside family on exactly this head, or of one part of it, has a HIGH finding. |
| `ci` | A required check of `main` is red, pending or absent on this head. |
| `gate-sentence` | It changes a gate path, or loses or renames a Rust test, and no counting review says so. |
| `main-red` | The [main state](landing-train.md) does not admit a merge (`plangraph main-state`). A body line `EXCEPTION:main-red-fix` is passed as the exception. |
| `queue-full` | It changes code and 3 code pull requests are already queued. A pull request of specifications and changelogs only is not capped. |
| `pace` | It would be the third code entry and no queued merge run [leaves room](#order-and-pace). |
| `queued-before` | An enqueue of this head may have reached GitHub and it is not in the queue. |
| `deploy` | The deployment guard of [`queue-admit`](landing-train.md#queue-a-reviewed-pull-request) refuses the tip of `main`. It is asked only for a head without another refusal. |
| `unreadable` | The commits, paths, reviews or checks of this one pull request cannot be read. A completed review with unreadable or conflicting answer copies or an explicit refusal names its run in the detail. The others go on. |

The tick reads handovers and review records from the resolved spawner state.
An exact head previously observed in the queue keeps its send receipt even
when GitHub has yet to create a merge group. If Keeper is unavailable, the
tick preserves the first observation of a continuing `queued-before` refusal.

A vote answer has one `VERDICT:` field. It may include the exact `HEAD:` and use
`FILES READ:`, `TESTS:` and `TEST-GAMING:` for evidence. Put each finding on one
severity line. A `REQUEST_CHANGES` answer must name a finding to count. An answer
with extra fields or prose cannot vote. Existing HIGH evidence still blocks entry.

The gate sentence is one line in the answer of a counting review, naming every changed gate path
and every lost test. Separate identifiers with spaces, commas or semicolons. Every identifier
must name a changed gate path or a test lost from that head.

```
NO-CHECK-WEAKENED: deploy/manifest.toml, tests::refuses_an_empty_head
```

A gate path (not a lost test) also counts when the review says it is the planned addition of one
item. The item must be one the head names, and the Keeper must have created it before the oldest
commit of the head:

```
PLANNED-ADDITION: plangraph:SOME-ITEM deploy/manifest.toml
```

Votes are read on the computer that runs the tick: run records and stored approvals. A run record
votes with the family witnessed for its run (`served_family`): without a known one it is no vote,
and the family of the declared leg never stands in. A shadow review and a copy of another
computer's run are no vote. A record of one part of a split review does not count; the stored
joined approval of the whole review does. The gate sentence of a part counts only with that
approval and a `PASS` of the part. An ordinary approval records only the declared legs and
does not vote by itself.

Every saved answer copy must agree for a review to count. A rerouted run needs the serving
attempt's own saved answer. An outside family's HIGH or explicit refusal blocks the exact
head even if that review is uncited. An unanswered or contradictory record without either
supplies no vote, and a later valid review can still be counted.

## Joined pull requests

A pull request whose commits since `main` are only merges that Git makes by itself joins the
heads it merges, its parts. It then counts their votes: it has a vote when every part has one, a
HIGH on any part refuses it, and its gate paths and lost tests are covered when each part's
reviews cover that part's. A commit of its own, or a change made inside a merge, requires a
review of the joined head from a family outside all its writers. The resolver's
`Writer:` trailer names one model and may identify its run.

## Order and pace

Two code pull requests enter the queue without looking at anything. A third enters once one of
them has a merge run that ended, or that lists all its jobs as placed with fewer than 10 left:
the suite selection is done, every unfinished job runs, and none of them is one other jobs wait
for, such as the build of the web check executables. At most 3 code pull requests are queued.

`~/.config/plangraph/land-queue.order` sorts the candidates: one pull request number (without
`#`) or head branch per line, `#` starts a comment. Listed ones come first, in that order. It
holds nothing back: a listed pull request that is not fit, or does not exist, is passed over.

## Local checks

The writer families and the lost tests of the heads are computed side by side, at most 4 at once.
An answer younger than 30 minutes for the same range of commits is used again (`checks.json`),
unless the program or the commit of its checkout changed since.
CI, votes, the queue and the deployment guard are read fresh on every tick.
The required-check reader uses both check runs and applicable commit statuses.
A failing required context is decisive even if another required context is pending.

## Runs nobody needs

After it filled the queue, the tick stops the test runs whose result is thrown away (D-7745):

- the merge run of a group that left the queue: its queue branch is gone and no queue entry
  names its commit;
- a `tests.yml` run of a pull request whose head was replaced by a newer one;
- a `tests.yml` run of a closed pull request. While its branch still ends on the run's commit,
  only a run of the closed head made no later than the close is stopped: any other may belong to
  a new pull request that GitHub does not list yet.

Runs on `main`, scheduled runs, other workflows and runs from a fork are never touched. When
runs, branches, the queue or the pull request cannot be read, nothing is stopped and
`last.json` names `test-runs`. When it acts, the tick reads the list twice, a minute apart, and
once more right before each cancel; a cancel is written to `cancelled-queue-runs.json` before it
is sent. The token must be allowed to cancel runs.

Both modes log each cancellation preview once per run in `stops.jsonl`, with its
mode, head, reason and outcome. Shadow ticks include new previews in `shadow.jsonl`.
Set `PG_LAND_QUEUE_STOPS=act` in act mode to enable cancellation independently of
queue selection.

## State

All files are in `~/.local/state/plangraph/land-queue/`.

- `last.json`: live tick time, mode, unreadable sources and per pull request its refusals, `queued` and
  `in_queue`. An act tick also reports which PRs outside the selector would queue.
- `queued.json`: a receipt per head the program tried. `checking`: nothing was sent, the next tick
  starts again. `sent`: the mutation may have reached GitHub; a head that left the queue is sent
  again only with a new head or after a person removes its entry.
- `checks.json`: the young answers of the local checks. The landing gate reads GitHub check-runs in the current tick.
- `github-answers-v1/`: complete job lists for finished train attempts, keyed by
  repository, run and attempt. Readers share a fill while the lock is available
  within their wait budget. A reader that times out fetches the list live.
  Damaged entries count as absent. The store expires entries after seven days
  and caps cached data at 64 MB.
- `stops.jsonl` and `cancelled-queue-runs.json`: [the stopped runs](#runs-nobody-needs).
- `shadow.jsonl`: shadow ticks and preview decisions for PRs outside an act tick's selector.

## When a source cannot be read

The tick then queues nothing and judges nothing. `last.json` names the source: `pull-requests`,
`merge-queue`, `required-checks`, `keeper-items`, `run-records`, `main-state`, `main-not-fetched`,
`queued-json`, `order-file`, `gate-paths`, `writer-families`, `token` or `enqueue`. `merge-runs`
is named when the runs of the queue cannot be read; only the third entry then waits. The oversight check
`landing.queue` reads `last.json` in act mode and the last timer tick in
`shadow.jsonl` in shadow mode. It reads the mode from `render.env` and then
applies `land-queue.env`, in service order. It raises one alarm for an unreadable source or
a missing or stale tick. Shadow observation skips damaged log lines, reports their count,
and keeps the latest readable timer tick. The stop log retains previously recorded
preview IDs even when a write ends mid-line. Live ticks own the refusal history.

## Native batch handovers

Set `PG_LAND_QUEUE_MODE=act` and `PG_LAND_QUEUE_ACT_PR=batches` to queue
exact heads in a writer's `chain/landing.json` when its `chain/pick.json`
identifies who gave the start. A single positive pull request number selects
that PR for a named trial. Other pull requests still receive shadow decisions.
A saved handover without a qualifying feeder pick stays in shadow with the
`missing-pick` refusal. The controller keeps the worker's handover for later ticks.
With the selector unset, act mode queues every eligible pull request. In every
act scope, a head carrying a batch vote needs the exact handover from the
voting writer's run. The handover counts only with the cited completed review record.
Any guarded-path coverage in the receipt must appear in that record's answer.
For another host's cited seat, the tick can use the Keeper's protected
`spawner_records_dir` mirror from `~/.local/share/plangraph/keeper.json`.
An invalid selector prevents queue writes and is recorded in `last.json`.

An unreadable handover pauses queue writes for an unrestricted tick or a
batch-selected tick. A numbered trial can still queue its selected PR when
every unreadable handover identifies a different PR.

The tick reads GitHub for all live handovers in scope and records the first time
each refusal held in `last.json`. The controller writes `landing-queue.json`
with the reviewed head and PR number, and adds the merge commit, merge time
and merge run when it observes a merge. A moved head pauses queueing. Two consecutive
live observations of the same replacement head end the handover and let claim
maintenance release the claim. A tick with duplicate handovers confirms the PR
head before recording moves and uses that confirmed read to judge the selected
handover. A refused handover cannot displace a live one
after a stale forge read. Ended handovers are excluded from duplicate selection. A batch vote still
needs a live handover for its writer and head, even if the reviewed head returns.
Observations of superseded heads are saved in `handover_moves` in the live tick.
They leave the selected head's queue decision independent of claim retirement.
A replacement head with ordinary review evidence goes through the selected scope's usual checks.
A complete final shadow or stop-preview JSON record remains valid without a
trailing newline. Guard coverage uses the same line boundaries as vote metadata.
A saved merge also settles duplicate
handovers if a fresh pull request read is unavailable. A failed merge group keeps
its PR out of the queue and reports the available check or workflow evidence.
After a PR leaves the queue, the tick classifies the observed and replacement
groups independently. A refusal from either group settles the head. If neither
group yields a refusal, an error from either read marks the handover unreadable.
For an unobserved group the tick requires the reviewed head as the group
commit's PR-side parent.
Sent receipts continue
to fence the head when a request's outcome is uncertain.
