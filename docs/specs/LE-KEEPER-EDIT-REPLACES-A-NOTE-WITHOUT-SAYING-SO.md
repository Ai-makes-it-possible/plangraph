# LE-KEEPER-EDIT-REPLACES-A-NOTE-WITHOUT-SAYING-SO

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-EDIT-REPLACES-A-NOTE-WITHOUT-SAYING-SO` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. e2b14711a7a54288af5efcb5660b217d85015c0a31e95a1ce3f682a0a9edfff3
- tree SHA-256. 7dff4dc985febba373048a50b5fd3e38cbd171e2ac0ac44a183dde348e691a93
- evidence_after_deploy. Use a fixture item to read back a guarded edit, explicit replacement and append. Record results without copying live note contents.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Guard stored note text against accidental replacement and expose it through both forms of keeper show.

## Decision sources

`src/plangraph/keeper/store_create.py::_edit` permits note edits and has active-item and note readback checks. `src/plangraph/keeper/store_read.py::_show` builds public show JSON without the note at base. Evaluate only an explicit note change against currently stored bytes and accept replacement only on boolean `replace_note: true`. An omitted note retains its value.

## State and ownership

Within the same write transaction, compare current and candidate non-empty lines and refuse with the count of those dropped unless authorized by the flag. Never expose discarded text in the refusal. Append keeps the old bytes as an exact prefix. An edit failure leaves note, other fields and events unchanged. A concurrent append always merges against fresh state or conflicts, never overwrites from stale show. Strip request-only controls from stored fields and apply existing caps and credential validation to the final note.

## Call paths

The Rust client routes `plangraph keeper --as ROLE define --edit`, including `--append-note`, through authenticated edit_definition; `src/plangraph/keeper/api.py:528` is the direct HTTP door. Bind the edit guard and show projection before the server starts its HTTP thread. Cover `src/plangraph/keeper/store_ops.py::_edit_op` so batch cannot bypass the guard. The compact `show` prints first line and length, and `show --json` returns the complete stored string through the existing show authorization. The show path does no read-time redaction (`src/plangraph/keeper/store_read.py:175–230`, `src/plangraph/keeper/api.py:418–421`). Apply the existing write-time text checks to the resulting note.

## Reuse

Reuse active-state, epoch, note validation, auditing and unchanged-field rules in `src/plangraph/keeper/store_create.py::_edit`. Reuse the native client profile and `src/plangraph/keeper/cli_output_verbs.py::cmd_define` JSON file shape. Preserve the existing read formatter through the binding with a compact note augmentation rather than duplicating unrelated fields.

## Tests

`edit_without_replace_refuses_and_preserves_all_fields` invokes CLI and direct HTTP, then compares events and item state. `explicit_replace_accepts` tests boolean true versus false and invalid values. `append_preserves_exact_prefix` checks blank lines, CRLF, empty note and a concurrent append. `show_provides_compact_and_full_note` checks both formats and authorization. Add clean-path batch and failed batch cases.

`batch_note_guard_preserves_atomicity` covers both successful and refused edits in a batch.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `edit_without_replace_refuses_and_preserves_all_fields` | `rust/plangraph-cli/tests/keeper_definition_note.rs` | new |
| X2 | `explicit_replace_accepts` | `rust/plangraph-cli/tests/keeper_definition_note.rs` | new |
| X3 | `append_preserves_exact_prefix` | `rust/plangraph-cli/tests/keeper_definition_note.rs` | new |
| X4 | `show_provides_compact_and_full_note` | `rust/plangraph-cli/tests/keeper_definition_note.rs` | new |
| X5 | `batch_note_guard_preserves_atomicity` | `rust/plangraph-cli/tests/keeper_definition_note.rs` | new |

## Non-goals

Preserve note-related merge and no-deploy behaviors and the same principals for read and edit. Keep definition creation and preview outside the edit form.

For mapped documentation, revise the existing edit definition and show descriptions in place in `docs/KEEPER.md:193–197,547–553` and put additional detail in `docs/contract/keeper-contract-v1-routes.md`. Keep the shared keeper guide at or below its starting line count (994 at this base), including after combining these specs.

## Acceptance

Run the card checks against disposable PostgreSQL and verify CLI, HTTP and batch results. Capture the status token and count on refusal and compare stored note bytes directly.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- How should duplicate non-empty lines and line endings count? Default proposed: compare exact line occurrences as a multiset, recognizing LF and CRLF delimiters. Option: count distinct missing lines. Preserve exact stored bytes for append in either case.
- What append wire shape should the CLI send? Default proposed: a distinct `append_note` field under `fields`, mutually exclusive with replacement or a replacement note. Option: a mode field alongside `note`, documented for all edit doors.
- How should `show` measure length? Default proposed: Unicode scalar count of the stored note, labeled as characters. Option: UTF-8 byte length labeled as bytes.
