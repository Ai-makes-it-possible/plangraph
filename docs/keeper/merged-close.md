# Merge close: restarts and rewritten commit ids

This page covers which branches stop a close, how a `Closes:` row closes a
decision-only item, how the scheduled merge jobs wait out a restart of the
Keeper, how the close reads the install watch, and how the Keeper reads commit
ids after a history rewrite. Restart the Keeper service
(`plangraph keeper-policy serve-merge-refresh`) after you install a release.

## Lane classes at close

A lane is a branch whose name holds the item's key. A lane stops the close of
its item only when it may carry work that the default branch does not have.
Each lane head is compared with one fixed commit of the default branch.

| Class | Meaning | Stops the close |
|---|---|---|
| `merged` | The head is an ancestor of the default branch. | no |
| `superseded` (`identical`) | Every path the lane changes is byte-identical on the default branch. | no |
| `superseded` (`same_item`) | For each differing path, the commit that gave the default branch its content is later than the lane, carries the item's `Plan-Item` trailer and is no revert or `Train N: drop`. | no |
| `unmerged` | At least one path is work that the default branch does not have. | yes |
| `unknown` | Git could not prove the answer. | yes |

A merge that only brings one side's change into the default branch is followed
to that side, also with more than two sides. A merge that chose something else,
for example an older version over a newer one, must carry the trailer itself. A
file that became a directory is judged by the commit that made the change.

A lane is `unknown`, for example, in a shallow repository, with replaced
objects, with more than one merge base, with more than 200 differing paths, when
a read runs out of time, or when a close cannot list the branch heads. The local
and the remote copy of a branch must both be finished. Every branch with the
item's key counts, also one that a cut list leaves out, unless the pull request
of that branch head is verified closed on the repository that `origin` names now
(local and `origin` branches only). When the forge does not answer, the close
goes on only if Git alone proves every lane finished.

The merge index refresh computes the content proofs, so a scheduled close finds
them after a restart. A close reads the current lane heads: a head that moved
since the refresh has no proof yet and stays `unknown`.

The manual close, the automatic pass and `show` read the same answer. The reply
of `close_merged` and the rows of the automatic pass list every lane with its
class. A scheduled pass names the lanes of the closed keys in `closed_lanes`,
and `plangraph merge-close` prints one `lane` line for each.

## Closes rows for decision-only items

A decisions row with `Closes: <key>` and no commit id lets `md-sync` close an
item that ships nothing. The Keeper adds the missing steps to the same
`md-sync` batch: the note, the `decision` evidence and `close_on_decision`. The
wrapper reads the fields it needs to plan those steps and passes the original
request values through to Keeper's validation.

All of these must hold:

* the item is open, is no operator task, has review tier `none`, and asks for no
  evidence kind other than `decision`;
* the item has no `Live:` clause;
* the row is on the protected `origin/main`, a router wrote it, and it closes
  the item by a bare token;
* when the item still lacks live evidence, the row says why nothing is deployed:
  `no deploy needed: <reason>`. This statement starts the row text or a
  sentence of it and stands outside quotes; after `e.g.`, `i.e.`, `cf.` or
  `vs.` it is an example, not the row's statement.

When one is missing, the item stays in review and `md-sync` logs one line,
`<key> stays in review: <code and reason>`, with codes such as
`live_evidence_missing` and `evidence_unverified`. For each item it closes,
`md-sync` logs `<key> closed on D-<n>: no deploy needed: <reason>`, and a
preview says `would close`. An item that an earlier pass already moved to review
is not touched.

The Keeper reads the protected decision log once per batch with its own row
parser, and the close check uses that same text. Inside the write transaction it checks the item's note
again. When the note changed or the close check refuses, the item stays in
review and the other steps of the batch still run.
## Installation watches

During apply, Keeper visits known watches and retries failed saves before
paging through retained runs. The journal reports `install_watch` for saves
and `install_watch_save_failed` for failures. Preview leaves receipts intact.
Keeper withdraws prior proof and keeps readiness pending until Stage 2d binds
the writer, reviewed head, PR and merge run, the pinned deployment scope is
available, and controller-owned transport can carry the receipts.

The reducer measures two hours of healthy observations, or 24 hours for core
pipeline components. Activation, boot or long-running invocation changes and
gaps over 20 minutes break continuity. A coverage revision can advance within
the same activation. Observed failures survive host recovery and loss of
landing authority. A verified empty scope records `no_install` with the
selected landing's acceptance digest.

### Close on the watch

The scheduled merge-only close reads the newest install receipt of the
controller for each item (same repository, any run that names the item). An
item whose receipt is `pending` or `failed`, or `installed` without a finished
watch on every computer, is refused with `evidence_unverified` and a reason that
starts with `install_watch:`. An `installed` or `no_install` receipt lets the
close go on, and the closed row carries `install_proof` (run, state, acceptance
digest, observation time). An item no receipt names keeps the merge-only rules.
A computer without a landing registry file, or that is not the single
orchestration host, has no watch and closes as before. When the registry exists
but the controller's repository or receipt folder cannot be read, the items of
the last good read stay held with the reason
`install_watch: KEY held, the controller's receipts are unreadable (...)`;
other items close as before. The keys of the last good read are saved in
`install-watch-keys` under the Keeper's `STATE_DIRECTORY`, so a restart keeps
them. Without a saved read every scheduled close is held, with the same reason
and the words `no earlier read is saved`. A run entry, install receipt or landing
receipt that cannot be read, and a receipt folder that vanished after items were
known, count as unreadable. The proof read for the close is the one stored. A
close whose landing named no merge commit is matched to a later failure by run.

### A watch that fails after the close

The close keeps its `install_proof` (with repository and merge commit) as an
`install_proof` row of `keeper_deployment_audit`. In each scheduled apply the
Keeper reads the closes with such a row and no `install_fault` row. When the
newest receipt of the item, for the same repository and the same merge commit, is
`failed`, it writes one `install_fault` row (item, repository, merge commit,
receipt and a reason) in one statement that skips an existing row, so a repeat or
a crash leaves one. The pass report lists the faults under `install_faults` until
an open regression item (`corrects` the closed item) answers them.

The Keeper files no incident itself: its identity `system` holds no right to.
`incident` needs role `l1` or `router` (`src/plangraph/keeper/store_cards.py:37`),
and creating the regression item needs `_may_manage`
(`src/plangraph/keeper/store.py:340-347`, called at
`src/plangraph/keeper/store_create.py:181`). A session with the l1 or router
profile files the incident on the done item; the hook opens the
`<ID>-REGRESSION-<n>` item and the report ends. Items closed by hand or without a
proof are never read. The item itself stays `done`: the true reopen is open work
of `KEEPER-REVERT-FALSE-CLOSE`.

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
refresh or a restart. The unit counts such skips and exits 1 on the third in a
row; `merge-close --keeper-scope` started by hand, without `--scheduled`, exits 1
on the first. A restart is seen when `plangraph-keeper.service` has a
new `InvocationID`. A Keeper that was not restarted since the upgrade names no
generation: the scheduled close fails on its `running` reply at once, and the
reconciler fails at the end of its wait unless it saw a restart. The next timer
run does the work, and the reconciler keeps its last proposal file. A refresh
that starts between the wait and the apply is also a skipped tick: the Keeper
answers `pending` and applies nothing.

The job still fails on a `failed` refresh status, a refused request, a rejected
token, a lost reply of the apply request, or a Keeper that does not answer and
shows no restart. A timed-out proposal request of `reconcile-merged` is the
exception: it applies nothing and counts as a skipped tick. The full rebuild and
the preview do not wait.

## A default branch that moves during a pass

A push to one project while a closing pass or a report runs holds only that
project. The index built before the push stays the evidence for its landings.
Every other project is judged and closed in the same pass.

- The closing pass lists the moved project in `scan_errors` as
  `merge_index_tip_changed`. Its items wait, with that reason and the project's
  name, and close in the next pass.
- The hourly report counts the moved project at its indexed commit and names it
  in `moved_projects`. It names a project it could not read in
  `unread_projects` and leaves that project's items out of the counts. A count
  of zero with an unread project neither raises nor clears the alarm.
- A report stays refused when it has a further page or the scan has no
  readable project.

The Keeper daemon judges the report before its route checks it. A report that
reached every item carries the judged errors in `scan_reasons`, with
`scan_errors` empty. A Keeper served without the daemon judges nothing and
refuses a report with any scan error.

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
