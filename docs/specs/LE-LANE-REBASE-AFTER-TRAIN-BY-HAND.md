# LE-LANE-REBASE-AFTER-TRAIN-BY-HAND

- plan_source: Supplied Keeper digest for `plangraph:LE-LANE-REBASE-AFTER-TRAIN-BY-HAND`; D-6806, rule 3.124, D-7171 and D-7267.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: fc238dcf19e031ffa67a8bac9b234516e6fd9f10a02f5e8ab87cac4a238b3393
- tree SHA-256: c19626070a6af44e0863e4114e5ef5c0641edc5ce9ff68b287aaf1994087ca3d
- evidence_after_deploy: Capture two independently owned pull requests after a real main advance. Record each original head, current base, merge probe result and review disposition, and confirm neither PR acquired the other batch’s commits.

## Objective

Keep review admission moving after main advances while preserving each batch’s branch ownership and review evidence.

## Decision sources

- The train 33 incident in the digest establishes the failure and the foreign-commit risk. D-6806 raised the item's priority. Rule 3.124(3), D-7133, removes automatic per-part remerges on main moves. D-7267 (decision log row at `router/docs/decisions-log.md:7033`) puts each batch on its own PR and preserves passing reviews for unchanged reviewed blobs. The historical `land-train relane` patch at `1cc834ef9` is prior evidence for isolated fetches. The active queue path needs no post-merge branch sweep, forced push, PR retarget, or numbered successor branch.
- D-7171 amends D-5661. A new writer still starts from current main. An existing fixed review head may run against an older base after a clean merge-tree check against freshly pinned main. `native_writer_base.rs::prepare_review_base` already computes the merge basis. `native_batch_steps_actions.rs::review_run` already recognizes a moved basis and a changed fast-check stamp. The retained failure is the race between preparing the basis and admitting the seat, including cached retry decisions after a restart.

## State and ownership

The active native run owns its run-private pin and worktree. Resolve the exact source head from its local branch record and the exact default ref from its registered remote. Fetch into an explicit destination with `--no-write-fetch-head`, under the existing supervisor lock and run namespace. Before retrying, recapture the source head and its expected stamp. A changed stamp keeps the refusal from `native_batch_steps_actions.rs::review_run`, including the `base_stale retry moved the fast-check stamp` detail. Save the stale response and terminate that admitted retry before any new seat call. On a later normal admission, the owner supplies a fresh exact-head stamp and matching review basis. A changed head likewise requires fresh admission. A fetch or merge probe failure records the refusal and leaves the PR and lane branch untouched. Resume refreshes the base and recomputes any outstanding retry against the same lane.

## Call paths

Apply the refresh to both the native batch review retry and the older native writer review retry at their existing `base_stale` responses. Reuse one `prepare_review_base` check per attempt. If the result cleanly merges and the existing stored review still covers exactly the reviewed blobs, retain its evidence under the normal review admission rules. Otherwise review only the changed in-scope delta. Genuine conflicts go to the batch's writer on its own branch. The current writer integration and push paths still validate fresh checks and commit ownership once the writer fixes the conflict. Admit zero retries from a foreign part's head, a missing ref, or a probe with an indeterminate result.

## Reuse

Use `native_writer_base.rs::pin_ref`, `prepare_review_base`, `probe_review_merge` and `bound_review_delta`. Keep the retry budget in the existing callers. Use the Git fixture pattern in `native_writer_base_tests.rs`. Review receipt checks continue to use the existing binding in `native_writer_review.rs::review_run`.

## Tests

- `main_move_lane_reuses_evidence_only_for_unchanged_review_scope` drives `Actions::review_run` with a basis move that leaves the reviewed scope and provenance unchanged. The base invokes the seat again. The failing assertion is zero additional seat calls and retention of the prior receipt in this case. A changed scoped blob or absent provenance is the regression control and requests one scoped review. Use the fake seat transport and real Git.
- `main_move_lane_retries_from_its_isolated_pin` extends the existing baseline control `native_writer_moving_main_tests.rs::native_writer_reviews_and_publishes_when_main_moves` with two independently owned heads and two main updates interleaved between preparations. Assert each retry preserves the lane tree and reads its own source and refreshed base.
- `main_move_lane_refuses_conflict_or_foreign_head_after_resume` is a negative regression control through the resumed native retry. Check failed fetch, conflict and unowned or dirty source head. A changed-stamp subcase must return the existing error and leave the seat call count unchanged.

## Non-goals

The GitHub merge queue owns candidate integration. The batch writer owns any conflict repair and branch update.

## Acceptance

Run the three named Rust cases. Land this item before `FIX-ROUNDS-ESCALATE-AFTER-THREE`. Its card declares the Keeper prerequisite for their shared edits to `native_writer_flow.rs`, `native_batch_steps_actions.rs` and `docs/spawner-operations.md`. In the deployed witness retain both branch identities and the review receipt or exact refusal.
