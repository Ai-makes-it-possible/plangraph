# Accepted-only beta candidates

This is the retired candidate flow. New work follows the
[pull request and merge queue rules](../../AGENTS.md#branches-and-landing).

The landing timer uses each native writer's recorded admission base and exact
accepted head. Parts can carry the base explicitly as `own_base`. The builder
replays only that linear range on main and retains the original reviewed head
and the rebuilt merge parent in the manifest. Verification reconstructs both.
A conflicting range stays in the waiting list with its pinned dependency while
the next counted range is tried.

The first candidate size is four batches. A green train adds a place, up to
eight. A red train halves the cap, down to one. The driver stores review wait
ages and the first split evidence per tested head in the repository's Git
common directory. It reserves at most two active candidate slots and parks a
green candidate when its exact delta acceptance has waited 30 minutes.

`plangraph land-train alpha --accepted --repo DIR --config FILE` cuts the same
counted ranges onto beta. The timer can publish a candidate as a train after
checking the exact live main and part heads.

## Recovering a train without a READY snapshot

Pin the failed train and the current main tip. For each batch merge in the failed train's
first-parent history, record both parents. The diff from the first parent to the merge shows
the integrated paths, including conflict resolutions. The second parent is the candidate
batch head. List every commit reachable from that head outside current main to detect work
from other batches that the builder would bring along. Keep repeated merges of the same batch
as separate rows so each row accounts for its own integrated changes.

Map the named CI failures to the changed test and implementation paths. Treat a path match
as a lead and replay the named test when attribution is ambiguous. Before adding a batch to
the recovery selection, resolve its passing review receipt at the exact candidate head and
verify that every dependency is on main or in the selection. Record missing or mismatched
receipts and excluded dependencies in the recovery report. Once the registrar can supply
the READY snapshot for the selection, build against the pinned main tip and run the selected
parts' named checks and the joined-tree preflight on the resulting head.

The [PR 1406 batch inventory](../landing-train-1406-batches.tsv) records the merge ranges,
CI failure candidates, and recovery disposition for each batch.
