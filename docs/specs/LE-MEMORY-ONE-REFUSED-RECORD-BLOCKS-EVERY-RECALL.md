# LE-MEMORY-ONE-REFUSED-RECORD-BLOCKS-EVERY-RECALL

- plan_source. Supplied item plangraph:LE-MEMORY-ONE-REFUSED-RECORD-BLOCKS-EVERY-RECALL, priority 8, review tier high. SHA-256 4802e93737867126c2f5a2c7132bd59db85ac75d4f27689e0f36dee72642596c of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. f92f1a97958c24d9e6a440d04aa42dfcc19d7e2aa0b137d7895a2dd623b1fdba
- tree SHA-256. 3dbb65d9501ed66d8fe4419489a0126c1dc94a8ceebc210cd5d589a1b7d44c2f
- evidence_after_deploy. After normal deployment, retain one sync summary showing a positive verified count and a lower oldest retained age, with no stored text in diagnostics.

## Objective

A stored record that fails secret screening holds only its own key during recall and sync.

## Decision sources

`http_recall.rs::decode` already isolates unfinished records after 02c42ed80 and 03091c2ab. Its valid-state arm still propagates the record validation error for the entire snapshot. Use the existing validation classification. Suppress the rejected envelope and expose its composite key only when `shows` passes.

## State and ownership

Decode a record with rejected content and a valid saved state into the existing key-only non-finishable blocked path. Keep the identity in duplicate and orphan accounting and preserve the common pinned read commit. If the key itself fails screening, retain only the existing anonymous count. Keep structural snapshot failures fatal. Neither diagnostic nor response includes the original payload or other rejected fields.

## Call paths

Drive `http_recall.rs::Http::read_snapshot` through the normal transport, including its use by synchronization. Since local copy also uses `decode`, preserve its validation of a complete baseline and test that a blocked record cannot become a saved write.

- E1. HTTP recall and remember through the shared fixture.

## Reuse

Reuse `Unfinished`, `shows` and `key_only`, and keep write-side validation and same-key blocking in `io.rs` and `readback.rs`.

## Tests

- X1. E1, changed. cargo target og_memory::http::unfinished_tests::an_unreadable_state_or_row_is_named_and_left_as_it_is. Asserts B1's observable result. With one rejected record carrying a valid receipt and one good record, recall returns the good record and only the displayable key of the rejected one. A synthetic rejected value never appears in output and a new write with that value refuses.

## Non-goals

The failed copy diagnostic shipped in 02c42ed80. The owner's separate secret handling applies to any stored data evaluation.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | With one rejected record carrying a valid receipt and one good record, recall returns the good record and only the displayable key of the rejected one. A synthetic rejected value never appears in output and a new write with that value refuses. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
