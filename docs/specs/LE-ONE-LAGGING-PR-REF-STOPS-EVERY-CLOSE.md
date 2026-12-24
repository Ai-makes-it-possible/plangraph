# LE-ONE-LAGGING-PR-REF-STOPS-EVERY-CLOSE

- plan_source. keeper item plangraph:LE-ONE-LAGGING-PR-REF-STOPS-EVERY-CLOSE. Source digest SHA-256 38b14eab7033a8e3d6f3736ae755508388f3d9df2f95db9706aaeb8fa5a453f5 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 861a8269a4f07730aa5e6f588c98bc272196acaacaeb03cdb6a54fa68b0fcc51
- tree SHA-256. 8f4342e4db8d9c40a00acb983ebdc535ec37a88f62a63a673adbe15f3ce1bb84
- evidence_after_deploy. `plangraph merge-close --dry-run --key KEY` prints a `would-close` line for KEY, an item whose commits lie outside a repository with a lagging pull ref (a `refused` line also exits 0 and fails this check); without such a ref at deploy time, the recorded fixture of X1 and X2 is the proof.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A pull request whose pull ref lags behind its branch is read, and a repository whose pull request list cannot be read stops only the closes of items with evidence in it.

## Decision sources

At the base: `context_sources.py::work_index` drops the whole list and marks the index `stale` when one open pull request's `headRefOid` is not in the log or differs from `refs/keeper/pull/N/head`. `refresh_preview/scan.rs::read_index` then treats the repository as failed, and `store_close.py` refuses every item whose scan reaches it: `merge_refresh.rs::CloseScan::projects` skips only repositories that failed to fetch or ran out of time. The head of a same-repository pull request is in the log through its fetched branch, which `git log --all` reads.

Decided:

1. **A head in the log counts as read** (Python deletions only): the condition that demands the equal pull ref goes, and the fetch-failure branch keeps the list it got (`prs = None` goes there). A branch head that is in the log then counts, whether its pull ref lags or could not be fetched. The failed fetch still writes its reason and so `stale`; point 2 keeps that from mattering.
2. **A head that is nowhere** still drops the list. `scan.rs::read_index` refuses an index for `origin_stale` only, no longer for `stale` alone: a verified list is used as it is only while the two lists of point 3 are equal. An unverified one (`prs_unverified`), or any difference between those lists, publishes the index with its commits plus `prs_unread`, made by the new Rust module `pr_heads.rs`. Only such an index is reported in `scan_errors`, because the watcher and the plain dry run refuse on any entry there.
3. **`prs_unread` is the proof of what is unrelated.** `pr_heads.rs` lists the open pull requests (number and head) before `read_index` starts, so before its fetch of origin, and again after it, in every scan, verified or not: two more calls per repository. For each head of the first list that is not in the log it reads the commit list from the forge (`gh api repos/OWNER/REPO/pulls/N/commits --paginate`). It keeps the keys of their `Plan-Item` and `Plan-Item-Part` trailers and `complete`, which is false when the two lists differ (a pull request merged after the fetch at `context_sources.py:253` can be missing from a list that `work_index` calls verified), a read fails or runs out of the scan's time, a commit list holds 250 commits or more, or its last commit is not the head the first list named. The reason names at most three pull requests: `PR head commit unavailable: #191 branch head <sha>, pull ref <sha or none>`, or `open pull requests changed during the scan: #191`.
4. **The guard stands before the paths part.** A Rust hook refuses with `evidence_unverified: <project>: <reason>` in `_auto_close_one`, in `_note_merged_parts` (the path without a full landing) and in `delivery_proofs`, when the item's scan reaches a repository with `prs_unread` and one of these holds: it is the item's project or named `Merge-Repo`; any commit of its log, on any ref, carries the item's `Plan-Item` or `Plan-Item-Part` (read from the index's `_log`, not from `trailed`, which has no parts); an unread head carries it; or `complete` is false. Other items close as usual.
5. A repository whose origin cannot be fetched is treated as today.

"A list that cannot be read" in the item is the list the program drops. When the forge gives no list at all, `complete` is false: nothing then proves an item unrelated, because an unread head could hold its only trailer.

## State and ownership

The Keeper's merge scan owns the index of one generation; `prs_unread` lives and dies with it. No stored state changes.

## Call paths

- E1. The daemon's merge scan reads a repository (`work_index`, `scan.rs`).
- E2. The automatic close judges one item.

## Reuse

The commit records of the index, `delivery.rs::refused`, the test Keeper and fake forge of `scope/tests`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::lagging_ref::a_head_present_through_its_branch_counts_as_read. Asserts B1's close with a lagging ref and with a failed pull-ref fetch whose `stale` index still closes.
- X2. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::lagging_ref::the_item_of_the_other_project_closes. Asserts B2's production path with two projects and an unavailable head in one.
- X3. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::lagging_ref::an_item_with_evidence_in_the_unread_repository_is_refused. Asserts B3's home, hinted, branch-commit and part-only cases (no close and no merged-part note), a missing head that holds the only link, also when its pull request merges between the two lists, a verified list that omits a pull request merged after the fetch (no close), and a failed forge read.
- X4. E1, changed. cargo target plangraph-cli::keeper_policy::pr_heads::tests::the_reason_names_the_pull_request_and_both_commits. Asserts B3's text, the missing ref, the limit of three, and `complete` false at 250 commits, for a head that moved and for two lists that differ.

## Non-goals

Not covered: a pull request opened and closed again between the two lists.
No change to the forge, no retry loop, no new command, no new Python behaviour, no change to the handling of an unreachable origin.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A lagging pull ref with the head on its branch changes nothing. | X1 |
| B2 | E2 | An unread repository does not stop items without evidence in it. | X2 |
| B3 | E1 E2 | An item with evidence there is refused, with the pull request and both commits. | X3 X4 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
