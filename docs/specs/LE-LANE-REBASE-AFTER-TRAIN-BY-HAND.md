# LE-LANE-REBASE-AFTER-TRAIN-BY-HAND

- plan_source: Supplied Keeper digest for `plangraph:LE-LANE-REBASE-AFTER-TRAIN-BY-HAND`; D-6806, rule 3.124, D-7171 and D-7267.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 61a7646d18415d84aad562879ab0a88392393de729550a5a54855255394841d7
- tree SHA-256: e82c6bf64b699b55a007bbd86643100c2e0191675458f8f63a502d5e7a0a9fe7
- evidence_after_deploy: Capture two independently owned pull requests after a real main advance. Record each original head, current base, merge probe result and review disposition, and confirm neither PR acquired the other batch’s commits.

## Objective

Keep review admission moving after main advances while preserving each batch’s branch ownership and review evidence.

## Decision sources

- The train 33 incident in the digest establishes the failure and the foreign-commit risk. D-6806 raised the item's priority. Rule 3.124(3), D-7133, removes automatic per-part remerges on main moves. D-7267 (decision log row at `router/docs/decisions-log.md:7033`) puts each batch on its own PR and preserves passing reviews for unchanged reviewed blobs. The historical `land-train relane` patch at `1cc834ef9` is prior evidence for isolated fetches. The active queue path needs no post-merge branch sweep, forced push, PR retarget, or numbered successor branch.
- D-7171 amends D-5661. A new writer still starts from current main. An existing fixed review head may run against an older base after a clean merge-tree check against freshly pinned main. `native_writer_base.rs::prepare_review_base` already computes the merge basis. `native_batch_steps_actions.rs::review_run` already recognizes a moved basis and a changed fast-check stamp. The retained failure is the race between preparing the basis and admitting the seat, including cached retry decisions after a restart.

## State and ownership

The active native run owns its existing run-private pin and its worktree. Resolve the exact source head from that run's local branch record and the exact default ref from its registered remote. Fetch with explicit destination and `--no-write-fetch-head`. Use the run identifier in the pin namespace and the existing supervisor lock. Before retrying, recapture the source head and its expected stamp. A changed source head or stamp follows the normal check and review path. A fetch or merge probe error records the existing refusal and leaves the PR and the lane branch untouched. Retain the previous review binding in the run record. Resume must refresh the base and recompute any outstanding retry against the same lane.

## Call paths

Apply the refresh to both the native batch review retry and the older native writer review retry at their existing `base_stale` responses. Reuse one `prepare_review_base` check per attempt. If the result cleanly merges and the existing stored review still covers exactly the reviewed blobs, retain its evidence under the normal review admission rules. Otherwise review only the changed in-scope delta. Genuine conflicts go to the batch's writer on its own branch. The current writer integration and push paths still validate fresh checks and commit ownership once the writer fixes the conflict. Admit zero retries from a foreign part's head, a missing ref, or a probe with an indeterminate result.

## Reuse

Use `native_writer_base.rs::pin_ref`, `prepare_review_base`, `probe_review_merge` and `bound_review_delta`. Keep the retry budget in the existing callers. Use the Git fixture pattern in `native_writer_base_tests.rs`. Review receipt checks continue to use the existing binding in `native_writer_review.rs::review_run`.

## Tests

- `main_move_lane_retries_from_its_isolated_pin` drives the production native review retry with two independently owned fixture heads and two main updates, one after the first seat preparation. Interleave ref updates. Assert each retry prepares against its own source and refreshed main and leaves both original lane trees and refs intact.
- `main_move_lane_reuses_evidence_only_for_unchanged_review_scope` drives that caller twice, first with matching provenance and unchanged scope, then with a changed scoped blob or absent provenance. Assert reuse in the first case and exactly one scoped review request in the second. Use a fake seat transport and real Git.
- `main_move_lane_refuses_conflict_or_foreign_head_after_resume` drives the resumed native retry, checks the refusal detail and confirms no seat or branch mutation. Include a dropped fetch, a foreign commit and a dirtied worktree.

## Non-goals

The GitHub merge queue owns candidate integration. The batch writer owns any conflict repair and branch update.

## Acceptance

Run the named Rust cases in the card and confirm all three execute. In the deployed witness retain both branch identities and the review receipt or exact refusal. The normal queue path owns integration with main.
