# Land queue

`plangraph land-queue tick` puts every open pull request that passes the landing rule (D-7658)
into the GitHub merge queue. A user timer on the keeper host starts it each minute; no session
and no script does this work. The tick never removes a queue entry and never cancels or reruns
a run.

## Land queue tick

Without `PG_LAND_QUEUE_MODE=act` the tick is the shadow: it enqueues nothing and appends what it
would do to `~/.local/state/plangraph/land-queue/shadow.jsonl`. Switching after the shadow day is
one line in `~/.config/plangraph/land-queue.env`, template
`deploy/systemd/land-queue.env.example`. The token of the unit must then be able to queue.

Pull requests are judged oldest number first. A head is queued when none of these refusals holds;
a pull request lists all that hold.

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
| `queued-before` | An enqueue of this head may have reached GitHub and it is not in the queue. |
| `deploy` | The deployment guard of [`queue-admit`](landing-train.md#queue-a-reviewed-pull-request) refuses the tip of `main`. It is asked only for a head without another refusal. |
| `unreadable` | The commits, paths, reviews or checks of this one pull request cannot be read; the others go on. |

The gate sentence is one line in the answer of a counting review, naming every changed gate path
and every lost test (the test name, or `file::name`):

```
NO-CHECK-WEAKENED: deploy/manifest.toml tests::refuses_an_empty_head
```

Votes are read on the computer that runs the tick: run records and stored approvals. A run record
votes with the family witnessed for its run (`served_family`): without a known one it is no vote,
and the family of the declared leg never stands in. A shadow review and a copy of another
computer's run are no vote. A record of one part of a split review does not count; the stored
joined approval of the whole review does. The gate sentence of a part counts only with that
approval and a `PASS` of the part. An ordinary approval records only the declared legs and
does not vote by itself.

## State

All files are in `~/.local/state/plangraph/land-queue/`.

- `last.json`: time, mode, unreadable sources and per pull request its refusals, `queued` (in the
  shadow: would queue) and `in_queue`.
- `queued.json`: a receipt per head the program tried. `checking`: nothing was sent, the next tick
  starts again. `sent`: the mutation may have reached GitHub; a head that left the queue is sent
  again only with a new head or after a person removes its entry.
- `shadow.jsonl`: one line per shadow tick.

## When a source cannot be read

The tick then queues nothing and judges nothing. `last.json` names the source: `pull-requests`,
`merge-queue`, `required-checks`, `keeper-items`, `run-records`, `main-state`, `main-not-fetched`,
`queued-json`, `gate-paths`, `writer-families`, `token` or `enqueue`. The oversight check
`landing.queue` raises one alarm while the last tick names one or `last.json` is older than
10 minutes, and clears it by itself.
