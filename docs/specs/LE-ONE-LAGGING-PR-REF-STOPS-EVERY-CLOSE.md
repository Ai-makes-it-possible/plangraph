# LE-ONE-LAGGING-PR-REF-STOPS-EVERY-CLOSE

- plan_source. keeper item plangraph:LE-ONE-LAGGING-PR-REF-STOPS-EVERY-CLOSE. Source digest SHA-256 38b14eab7033a8e3d6f3736ae755508388f3d9df2f95db9706aaeb8fa5a453f5 (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 5b8e5f4fb8dcbe5ae0c14d9043eb77fe5674a89ffddb213272b783a37eafa7b3
- tree SHA-256. f827a6e643ac784143a8b829d96353794a6b5b3eb8bbdc43c81b355a214adc0e
- evidence_after_deploy. `plangraph merge-close --dry-run` lists no `merge_index_stale` refusal for an item whose commits lie outside a repository with a lagging pull ref; without such a ref at deploy time, the recorded fixture of X1 and X2 is the proof.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A pull request whose pull ref lags behind its branch is read, and a repository whose pull request list cannot be read stops only the closes of items with evidence in it.

## Decision sources

At the base: `context_sources.py::work_index` drops the whole list and marks the index `stale` when one open pull request's `headRefOid` is not in the log or differs from `refs/keeper/pull/N/head`. `refresh_preview/scan.rs::read_index` then treats the repository as failed, and `store_close.py` refuses every item whose scan reaches it: `merge_refresh.rs::CloseScan::projects` skips only repositories that failed to fetch or ran out of time. The head of a same-repository pull request is in the log through its fetched branch, which `git log --all` reads.

Decided:

1. **A head in the log counts as read.** The condition that demands the equal pull ref is deleted (a Python deletion only).
2. **A head that is nowhere** still drops the list. The reason names each such pull request with both commits, at most three: `PR head commit unavailable: #191 branch head <sha>, pull ref <sha or none>`. The new Rust command `keeper-policy pr-head-refusal` writes it; exactly one Python line calls it, the way `store_close.py` calls `close-scan-projects`, and every other Python change is a deletion.
3. **The list failure is not an index failure.** In `scan.rs`, when `origin_stale` is false and the only problem is the pull request list (head unavailable, fetch of pull heads failed, list unavailable), the index is published with its commits and the reason is kept as `prs_unread` of that repository. It is still reported in `scan_errors`.
4. **The refusal lies with the evidence.** `python/delivery.rs::delivery_proofs` refuses an item with `evidence_unverified: <project>: <reason>` when a repository with `prs_unread` is the item's own project or named `Merge-Repo`, or holds any commit, merged or on a branch, with the item's trailer. Other items close as usual.
5. A repository whose origin cannot be fetched is treated as today.

## State and ownership

The Keeper's merge scan owns the index of one generation; `prs_unread` lives and dies with it. No stored state changes.

## Call paths

- E1. The daemon's merge scan reads a repository (`work_index`, `scan.rs`).
- E2. The automatic close judges one item (`delivery_proofs`).
- E3. `plangraph keeper-policy pr-head-refusal`.

## Reuse

The trailer map `trailed` of the index, `delivery.rs::refused`, the test Keeper and fake forge of `scope/tests`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::lagging_ref::a_head_present_through_its_branch_counts_as_read. Asserts B1's close in the repository with the lagging ref.
- X2. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::lagging_ref::the_item_of_the_other_project_closes. Asserts B2's production path with two projects and an unavailable head in one.
- X3. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::lagging_ref::an_item_with_evidence_in_the_unread_repository_is_refused. Asserts B3's home, hinted and branch-commit cases and the named commits.
- X4. E3, changed. cargo target plangraph-cli::keeper_policy::pr_heads::tests::the_reason_names_the_pull_request_and_both_commits. Asserts B3's text, the missing ref and the limit of three.

## Non-goals

No change to the forge, no retry loop, no new Python behaviour, no change to the handling of an unreachable origin.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A lagging pull ref with the head on its branch changes nothing. | X1 |
| B2 | E2 | An unread repository does not stop items without evidence in it. | X2 |
| B3 | E2 E3 | An item with evidence there is refused, with the pull request and both commits. | X3 X4 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
