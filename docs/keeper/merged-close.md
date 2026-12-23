# Closing merged items

The Keeper service installs these four rules when it starts
(`plangraph keeper-policy serve-merge-refresh`). Restart the service after you
install a release.

## Lane classes at close

A lane is a branch whose name holds the item's key. A lane stops the close of
its item only when it may carry work that the default branch does not have.
Each lane head is compared with one fixed commit of the default branch.

| Class | Meaning | Stops the close |
|---|---|---|
| `merged` | The head is an ancestor of the default branch. | no |
| `superseded` (`identical`) | Every path the lane changes is byte-identical on the default branch. | no |
| `superseded` (`same_item`) | Each differing path was last changed by a later commit that carries the item's `Plan-Item` trailer and is no revert. | no |
| `unmerged` | At least one path is work that the default branch does not have. | yes |
| `unknown` | Git could not prove the answer. | yes |

A lane is `unknown`, for example, in a shallow repository, with replaced
objects, with more than one merge base, or when a read runs out of time. A lane
with more than 200 differing paths is `unmerged`. The local and the remote copy
of a branch must both be finished. A list of lanes cut at its limit counts every
branch with the item's key.

The same answer serves the manual close, the automatic pass and `show`. The JSON
reply of `close_merged` and the rows of the automatic pass list every lane with
its class. `plangraph merge-close` prints one `lane` line for each.
`close-merged --from-open` prints no lane line in its text form.

## Closes rows for decision-only items

A decisions row with `Closes: <key>` and no commit id lets `md-sync` close an
item that ships nothing. The Keeper adds the missing steps to the same
`md-sync` batch: the note, the `decision` evidence and `close_on_decision`. The
ordinary checks of each step still decide.

All of these must hold before the batch:

* the item is open, is no operator task, has review tier `none`, and asks for no
  evidence kind other than `decision`;
* the item has no `Live:` clause;
* the row is on the protected `origin/main`, a router wrote it, and it closes
  the item by a bare token;
* when the item still lacks live evidence, the row says why nothing is deployed:
  `no deploy needed: <reason>`.

When one is missing, the item stays in review and `md-sync` logs one line:
`<key> stays in review: <code and reason>`. The codes include
`live_evidence_missing` and `evidence_unverified`. An item that an earlier pass
already moved to review is not touched; `md-sync` logs it as held.

## Scheduled close during a refresh

A restart of the Keeper starts a rebuild of its merge index. The scoped apply of
`plangraph merge-close` first asks for the state of that rebuild and waits while
it runs. It asks again after a pause when the Keeper does not answer. After 150
seconds (`PG_MERGE_CLOSE_REFRESH_WAIT_SECS`) it prints
`refresh_pending	<seconds>	disposition=skipped-refresh` and exits 0. The next
timer run does the work. A refused request, a rejected token or a Keeper that
never answers still exits with a failure. The full rebuild and the preview do
not wait.

## Commit ids after a history rewrite

Load the commit map of the rewrite first, see
[the audit commands](../KEEPER.md#audit-a-git-history-rewrite). The Keeper then
checks a `commit+ci` evidence row that names an old commit id:

1. It runs the ordinary check. A passing row is not looked up in the map.
2. A refused row is checked once more when the map names its commit or its
   release floor. Git then reads the new ids.
3. CI is still asked about the recorded commit, because CI ran on that commit.
4. The merged pull request is looked up by the merge id from before the rewrite.

The stored evidence row stays as it is. A commit that the rewrite removed is
refused with `removed by the history rewrite`. When the map cannot be read, the
refusal stays and says `commit map unavailable`.

Other readers of commit ids, such as `keeper check`, the phase finish command
and the deploy checks, do not use the map in this way. A live rewrite also needs
the forge to keep the check runs and pull requests of the old commits. Prove
this on the forge before you rewrite a history.
