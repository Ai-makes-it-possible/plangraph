# Land queue

`plangraph land-queue tick` puts every open pull request that passes the landing rule (D-7658)
into the GitHub merge queue. A user timer on the keeper host starts it each minute; no session
and no script does this work. The tick never removes a queue entry and never reruns a run. It
cancels only [runs nobody needs](#runs-nobody-needs).

## Land queue tick

Without `PG_LAND_QUEUE_MODE=act` the tick is the shadow: it enqueues nothing and appends what it
would do to `~/.local/state/plangraph/land-queue/shadow.jsonl`. Switching after the shadow day is
one line in `~/.config/plangraph/land-queue.env`, template
`deploy/systemd/land-queue.env.example`. The token of the unit must then be able to queue.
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
| `high` | A review of an outside family on exactly this head, or of one part of it, has a HIGH finding. |
| `ci` | A required check of `main` is red, pending or absent on this head. |
| `gate-sentence` | It changes a gate path, or loses or renames a Rust test, and no counting review says so. |
| `main-red` | The [main state](landing-train.md) does not admit a merge (`plangraph main-state`). A body line `EXCEPTION:main-red-fix` is passed as the exception. |
| `queue-full` | It changes code and 3 code pull requests are already queued. A pull request of specifications and changelogs only is not capped. |
| `pace` | It would be the third code entry and no queued merge run [leaves room](#order-and-pace). |
| `queued-before` | An enqueue of this head may have reached GitHub and it is not in the queue. |
| `handover` | The batch writer, vote, pull request or head cannot be bound to one current local handover. |
| `merge-readback` | The batch queue entry or exact merge proof cannot be confirmed. |
| `merge-run-red` | The newest tests workflow for the observed merge-group commit completed unsuccessfully. |
| `deploy` | The deployment guard of [`queue-admit`](landing-train.md#queue-a-reviewed-pull-request) refuses the tip of `main`. It is asked only for a head without another refusal. |
| `unreadable` | The commits, paths, reviews or checks of this one pull request cannot be read; the others go on. |

A HIGH counts wherever the answer writes it: the word `HIGH` in any line outside quotes and code
fences, unless the words around it say there is none (`0 HIGH`, `no HIGH`, `HIGH: none`). A
finding line that says more after that, as in `HIGH: none of the callers checks it`, is a HIGH; a
line that only says there is none names no finding. A `REQUEST_CHANGES` answer that names no
finding is no HIGH and no vote.

The gate sentence is one line in the answer of a counting review, naming every changed gate path
and every lost test (the test name, or `file::name`):

```
NO-CHECK-WEAKENED: deploy/manifest.toml tests::refuses_an_empty_head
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

## Batch handovers

For an identified batch, the writer's current head, accepted vote and handover must bind
the same run, repository, item roster, pull request and head. Each claimed seat must have
a local completed review for that writer and head. The tick checks the voters against the
actual writer families and rechecks the handover at the send hook. The existing CI and
deployment rules still apply. Imported evidence waits for trusted origin import.

A batch counts as queued when GitHub returns its exact head and queue entry. A send can
be ambiguous, so the tick saves `sent` before sending and reads the queue again on the
next tick. While that receipt remains, disappearance from the queue leaves the head
waiting. In act mode an exact queue read stores the observed merge-group commit when
GitHub has built one. A merged batch requires the same commit on the merged pull request
and a successful completed tests workflow for that exact merge group. The controller
publishes those observations in `landing-queue.json` for the writer run.

## Joined pull requests

A pull request whose commits since `main` are only merges that Git makes by itself joins the
heads it merges, its parts. It then counts their votes: it has a vote when every part has one, a
HIGH on any part refuses it, and its gate paths and lost tests are covered when each part's
reviews cover that part's. A commit of its own, or a change made inside a merge, leaves the part
votes out, and only reviews of the joined head count.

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

The shadow cancels nothing and names each run once. One line per run, with head, reason and
`would-stop`, `stopped` or `failed`, goes to `stops.jsonl`. The same switch,
`PG_LAND_QUEUE_MODE=act`, turns on the queueing and the stops.

## State

All files are in `~/.local/state/plangraph/land-queue/`.

- `last.json`: time, mode, unreadable sources and per pull request its refusals, `queued` (in the
  shadow: would queue) and `in_queue`.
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
- `shadow.jsonl`: one line per shadow tick.

## When a source cannot be read

The tick then queues nothing and judges nothing. `last.json` names the source: `pull-requests`,
`merge-queue`, `required-checks`, `keeper-items`, `run-records`, `main-state`, `main-not-fetched`,
`queued-json`, `order-file`, `gate-paths`, `writer-families`, `token` or `enqueue`. `merge-runs`
is named when the runs of the queue cannot be read; only the third entry then waits. The oversight check
`landing.queue` raises one alarm while the last tick names one or `last.json` is older than
10 minutes, and clears it by itself.

The tick computes main-state afresh each time. Its GitHub reads go through the one client with stored ETags; see `docs/ci-watch.md`,
"GitHub request budget".

A head that GitHub refused with its request limit before queuing it (the `enqueue` refusal begins `NOT-SENT`) has its receipt set back to `checking` and is tried again after the reset.
