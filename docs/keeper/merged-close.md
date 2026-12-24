# Merge close: restarts and rewritten commit ids

This page covers two things: how the scheduled merge jobs wait out a restart of
the Keeper, and how the Keeper reads commit ids after a history rewrite. Restart
the Keeper service (`plangraph keeper-policy serve-merge-refresh`) after you
install a release.

## Scheduled close during a refresh

A restart of the Keeper starts a rebuild of its merge index. Two timers meet it:
`pg-merge-close.service` (`merge-close --keeper-scope --scheduled`) and
`pg-reconcile-merged.service`. Both wait while the rebuild runs and ask again
after a pause when the Keeper does not answer. The `--count` and
`--deploy-status` runs of `merge-close` fail at once on a lost connection. The
close waits up to 150 seconds and the reconciler up to 95 seconds
(`PG_MERGE_CLOSE_REFRESH_WAIT_SECS` changes both; the close never waits longer
than its pass limit of 400 seconds).

At the end of the wait the job prints
`refresh_pending	<seconds>	disposition=skipped-refresh` and exits 0 when it saw a
refresh or a restart. A restart is seen when `plangraph-keeper.service` has a
new `InvocationID`. A Keeper that was not restarted since the upgrade names no
generation: the scheduled close fails on its `running` reply at once, and the
reconciler fails at the end of its wait unless it saw a restart. The next timer
run does the work, and the reconciler keeps its last proposal file. A refresh
that starts between the wait and the apply is also a skipped tick: the Keeper
answers `pending` and applies nothing. A scheduled unit counts these skipped
ticks and exits 1 on the third in a row, see
[scheduled Keeper merge close](../keeper-operations.md#scheduled-keeper-merge-close).

The job still fails on a `failed` refresh status, a refused request, a rejected
token, a lost reply of the apply request, or a Keeper that does not answer and
shows no restart. A request timeout of the scheduled `reconcile-merged` is the
exception: it applies nothing, so it counts as a skipped tick, with or without a
restart. The full rebuild and the preview do not wait.

## Commit ids after a history rewrite

Load the commit map of the rewrite first, see
[the audit commands](../KEEPER.md#audit-a-git-history-rewrite). The Keeper then
checks `commit` and `commit+ci` evidence rows that name an old commit id:

1. It reads the project's map. A commit that the rewrite removed is refused
   with `removed by the history rewrite`, also when the checkout still holds it.
   When the map cannot be read, the row is refused with
   `commit map unavailable`.
2. It runs the ordinary check. A passing row keeps its answer.
3. A refused row is checked once more when the map records a rewrite. Git then
   reads the new ids.
4. CI is still asked about the recorded commit, because CI ran on that commit.
5. The merged pull request is looked up by each merge id from before the
   rewrite, then by the current one.

The stored evidence row stays as it is.

Other readers of commit ids, such as `keeper check`, the phase finish command
and the deploy checks, do not use the map in this way. A live rewrite also needs
the forge to keep the check runs and pull requests of the old commits. Prove
this on the forge before you rewrite a history.
