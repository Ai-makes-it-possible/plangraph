# DECISION-IMPORT-LEAVES-A-RETURNED-ITEM-OPEN

- plan_source. Supplied item plangraph:DECISION-IMPORT-LEAVES-A-RETURNED-ITEM-OPEN, priority 8, review tier high. SHA-256 074e13e6396253894b8ab2be575feacc9672bfc86c5912ee072b3d245eb734fd of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 7cec26408233a45065434afa6ca7ca5e4970668f845a1384a9022a5b05d8c9a0
- tree SHA-256. c9535c76ec669e712bcbde60f451f50c8c4f42ba595ecfb26b99b05c5a6cc063
- evidence_after_deploy. After merge, green CI and review outside every writer family, authorized rollout retains three hours of md-sync summaries and Keeper epochs for both incident items. Show no applied legacy_state move for either item and stable epochs. The planner omits the repeated legacy_state and in-review summary entries.

## Objective

An already returned decision and commit replay leaves the item open, and repeated returned note pairs compact to the last pair with a count.

## Decision sources

`review_return.rs::keep_named_commit` retains `Legacy move (epoch N): … Closes KEY@SHA`; `review_return` appends `Back to open (epoch N): …`. `tools/md_sync_dclose.py::_plan_sha` truncates the emitted commit token to eight characters. New moves carry the full resolved SHA or the exact token if full resolution is unavailable. For a historical marker require exact decision, canonical key and matching move/return epoch, and prove its abbreviation binds uniquely to the incoming commit or token in the same immutable decision row. A collision, ambiguity or malformed marker gives no replay credit. Preserve unmatched user text.

Fetched main 43b11372 retains the legacy move and review-return hooks and adds unrelated claim bindings.

## State and ownership

Check router role and unlocked state as in `store_legacy.py::_set_legacy_state`. On the open row, when the same decision/commit pair was returned, reply `{key: canonical item key, state: open, claimed_by: null}` from the observed row, with no epoch, round, note, updated_at or lifecycle event change for an already canonical note. `store_ops.py::_execute_ops` only collects this per-op result; unrelated operations still apply. On first encounter of repeated historical pairs for an exact identity, compact under the locked epoch/state with an `item_defined` note event only: leave the last complete original pair in place plus one count marker, remove prior matched pairs and preserve unmatched and user lines in order. Count includes all occurrences and is idempotent. A new decision or full commit takes the original path.

## Call paths

For apply_ops use the existing `_batch` transaction and operation savepoint, reading before forwarding. Standalone enters `review_return.rs::transaction` once, restores `_batch` on every return, and uses the existing dummy batch only while forwarding the original move. Compaction and return event writes use the checked note path. Port the unmerged planning branch of `_plan_sha` to Rust and have the existing Python entry delegate with one replacement call. Share the marker predicate with the Keeper wrapper. For a same-pair replay omit the would-be edit and legacy_state ops and the in-review summary entry. The new Rust planner emits a guarded note-only edit for repeated historical pairs with no legacy move. Keep the locked wrapper as a race and direct-import fence. `tools/md_sync.py::report` counts planned entries, so the Store no-op alone cannot satisfy the live summary.

- E1. Native review return, standalone and batched import, and the unmerged md-sync planning boundary.

## Reuse

Use `append_note`’s guarded update and event pattern, and the `_batch` bridge rather than a separate importer. Keep other legacy recovery paths unchanged.

## Tests

- X1. E1, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::python::review_return::tests::returned_import_is_idempotent_in_both_transaction_paths. Asserts B1's observable result. Run against the PostgreSQL Keeper bridge with a mandatory fixture DSN. Cover two exact replays, historical compaction and repeat, distinct decision and commit, wrong role, and unrelated apply_ops op still applied. Drive the native planner with historical SHA abbreviations and verify no replay operation reaches the planned legacy_state tally. Assert exact reply and no legacy-state event, plus stable note/epoch after canonical replay.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

The old high-tier skipped-close issue and ledger cutover retain their own behavior.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Same import never reopens review; other imports work, batch results stay compatible, and repeated pairs compact idempotently. | X1 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

Pin the Rust planner bridge at implementation without expanding the Python allowance. Test the exact pre-apply plan summary and the historical abbreviated SHA fixture as part of X1.
