# LE-A-PUSH-DURING-THE-CLOSING-PASS-STOPS-EVERY-PROJECT

plan_source: Keeper item of this key, priority 10, from the measurement of 2026-12-25 in the Keeper host's journal.
base commit: 49d9b71f4849aa1e67648a249613baa80e37d3bc
tree SHA-256: 40e0df4f5888626193bbd0720f812815e28cdd06
evidence_after_deploy: 24 hours of journal counts in which no closing pass and no hourly report fails because a default branch moved.

## Objective

A push to one project's default branch during the closing pass or the hourly report holds only that project's closes. Every other project is judged and closed in the same pass. The moved project is named and its items close in the next pass.

Unchanged guard: no item closes on a commit that was not indexed.

## Decision sources

Measured 12.54 to 16.34 UTC on 2026-12-25: 8 of 23 closing passes were spoiled because one default branch moved in the 80 to 100 seconds between the fetch and the check. In 16 hours, 5 of 16 report runs gave a report. LE-ONE-LAGGING-PR-REF-STOPS-EVERY-CLOSE covers the pull request list only.

## State and ownership

The warmed index of a project stays the only evidence of its landings. "Moved" means the project has an index and its default branch no longer matches it. It is decided per project, is held for one request only, and is never stored.

## Call paths

| Case | Place | Behaviour |
| --- | --- | --- |
| scope check before and after the pages | `refresh_preview/scope.rs` `retain_ready`, used by `daemon.rs` and the preview | drop the moved project from the pins and return its name; fail only when no pin is left and none moved |
| full rebuild | `refresh_preview/scope/full.rs` `settle_full` | settle the other projects' cursors |
| frozen close | native gate on `_close_merged_auto` | every indexed project stays readable; moved ones are listed in `scan_errors` as `merge_index_tip_changed` |
| one item | native gate on `_auto_close_one` | an item of a moved project is refused when applying, with the project's name |
| dry run | native gate on `_deploy_scan_current` | a moved project's deploy scan is judged at its indexed commit |
| hourly report | `watch_report::judge`, run by the close gate on the reader that the route gate marked | count the readable projects; name `moved_projects` and `unread_projects`; keep `scan_errors` only for an unfinished or wholly blind run |
| decision rows of the report | native gate on `_add_decision_reconcile_rows` | read them at the indexed commits, also for a moved project |
| alert observation | native gate on `_watch_merged_open` | a count of zero with an unread project records nothing |

A project that was never indexed stays unread: its items are not counted and it is named.

## Reuse

`retain_ready` already serves the scoped daemon pass. The gates use the existing binding of native callbacks to Store methods. No Python line changes: the Python whole-report refusals stay as the guard of a report that no daemon judged, and the judged report does not reach them.

## Tests

`cargo test -p plangraph-cli --lib -- moved`, over two real Git repositories on the production path:

| Case | Named test |
| --- | --- |
| peer moves, the other project closes, the peer's item closes next pass | `a_moved_peer_holds_only_its_own_items` |
| the Keeper's own project moves, the peer closes | `a_moved_home_project_does_not_stop_the_peer` |
| a moved index still counts for an ambiguous key | `a_moved_peer_still_makes_a_shared_key_ambiguous` |
| a delivery pushed after the index does not close | `a_delivery_pushed_after_the_index_waits_for_the_next_pass` |
| the report counts and names moved projects | `the_watch_report_counts_a_moved_project_at_its_indexed_commit` |
| the report names an unread project | `the_watch_report_names_the_project_it_could_not_read` |
| a report that read no project stays refused | `a_run_that_read_no_repository_is_still_refused` |
| the branch moves during the pages, before the check, or during a full rebuild | `a_branch_that_moves_during_the_pages_fails_no_pass`, `a_branch_that_moved_before_the_check_is_named`, `a_full_rebuild_skips_the_branch_that_moved` |

## Non-goals

No change to the pull request list, the index build, its time budget or a refresh that is still running.

## Acceptance

The tests above pass. Live, over 24 hours, the journal shows no closing pass and no hourly report that failed because a branch moved.
