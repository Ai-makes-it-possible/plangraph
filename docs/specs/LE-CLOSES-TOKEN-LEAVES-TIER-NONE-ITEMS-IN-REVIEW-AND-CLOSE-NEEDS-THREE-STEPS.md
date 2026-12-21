# LE-CLOSES-TOKEN-LEAVES-TIER-NONE-ITEMS-IN-REVIEW-AND-CLOSE-NEEDS-THREE-STEPS

- plan_source. Supplied keeper digest for `plangraph:LE-CLOSES-TOKEN-LEAVES-TIER-NONE-ITEMS-IN-REVIEW-AND-CLOSE-NEEDS-THREE-STEPS`.
- base commit. `38e38aaee`.
- card SHA-256. a48bd75179b8cf5e5ee6d832f0bb05ed201a56d9224a70a4b353a89aafdb5aeb
- tree SHA-256. 42329b9b645d08ea84000ac3e496fd8d3efe7087b570c2cc892ee4af3250a984
- evidence_after_deploy. Record a synchronized decision-only canary with one applied decision, one close transition and the pass output. Include a blocked example with its explicit refusal code.

## Objective

Apply a merged Closes token to an eligible tier-none item in one sync pass or report the exact blocker.

## Decision sources

D-6997, D-7000 and D-7003 describe the original closure detour. Main already plans evidence and close together in `tools/md_sync_dclose.py::_plan_decision`. That path adds a legacy move before its live-evidence check, so a hold can leave the item in review without a planned close. `tools/md_sync_dclose.py::_plan_listed` separately leaves a code item named without a commit in review. Keep that code path and the keyed-commit route. For an explicitly decision-only tier-none item, a unique protected, merged router decision with a whole bare Closes token is sufficient in the md-sync path. This supersedes the legacy move for that class. Direct decision close continues to require exact CLOSE as well as Closes under the decision-only close spec.

## State and ownership

Keep the recognized md-sync batch and its pinned source binding. Verify the external row independently from the protected merged decision source before trusting its bare token. A caller-supplied batch name, note or claimed decision ID alone confers no authority. Under Keeper's write lock recheck the item, decision and live/deploy proof. The shared native close authority records evidence and done together, or returns a precise blocker without partial decision evidence. Replay the same key and row as a no-op. A code, seat or deployment requirement still produces an explicit reason on the appropriate review path. A blocked decision-only item remains review-visible with the actual blocker. Accept an explicit no-deploy disposition only from the trusted structured source or verified existing item data.

## Call paths

Keep the installed md-sync caller at `tools/md_sync.py:394`, which uses the existing `apply_ops` endpoint (`src/plangraph/keeper/api_routes.py:243`). Install a Rust callback on the server's md-sync batch processing from the daemon ready hook. Use the validated batch name, source pin, selected operation group and authenticated router identity to choose the handler. For a matching decision-only group, replace its legacy move/evidence/close operations with one shared native decision transaction. A legacy-only blocked group still produces its verified blocker. If md-sync produces no ops, preserve the planner's existing held/refused log (`tools/md_sync.py:330` and `tools/md_sync_dclose.py::_held`); the daemon receives no call in that case. For existing applied groups, keep the batch's outer atomicity and one-pass retry/drop semantics. Return per-key outcome through the existing batch report so the installed sync logs it. Pass through unrelated or keyed-commit ops with their established validation and preserve ordering for dependent ops. The shared authority and its bridge are exported within the Keeper policy crate. The shared authority in LE-DECISION-ONLY-ITEM-CLOSE-PATH lands first, or both scopes land together.

## Reuse

Reuse the existing frozen md-sync operation plan as input and the native decision authority’s held-out verification of protected rows. Keep the existing apply_ops authorization, source-pin checks, savepoint and dry-run/rollback semantics. The frozen Python caller serves as the real entry point in the regression, with no source edit.

## Tests

- E1 · new · `rust/plangraph-cli/tests/keeper_decision_sync.rs` · `merged_closes_token_finishes_in_one_sync_pass`. Invoke unchanged md-sync on a declared tier-none setting with a protected merged bare Closes token and no CLOSE token. Check exactly one done event and current decision proof across replay.
- B1 · new · `rust/plangraph-cli/tests/keeper_decision_sync.rs` · `merged_closes_token_logs_precise_missing_proof`. Exercise denied authorization, unmerged source, blocked live proof and code items that need seats or deploy evidence. Assert exact reason in sync log and no improper done event.

## Non-goals

Preserve review tiers, explicit commit-token closes and the protected decision source.

## Acceptance

Run the card check with real md-sync subprocess, authenticated native Keeper and a protected fixture repository. Record the one-pass result, plus exact blocked-code and missing-proof messages. Verify the dependency on LE-DECISION-ONLY-ITEM-CLOSE-PATH is recorded before dispatch.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
