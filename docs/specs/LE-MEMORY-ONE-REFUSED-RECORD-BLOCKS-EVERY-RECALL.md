# LE-MEMORY-ONE-REFUSED-RECORD-BLOCKS-EVERY-RECALL

- plan_source. Supplied item plangraph:LE-MEMORY-ONE-REFUSED-RECORD-BLOCKS-EVERY-RECALL, priority 8, review tier high. SHA-256 3b679cb20fb36fcb914e266425a0d393ea75dca1b78f6f4511ab98997118ae5b of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. c219df72e6ad5a8edacc905d51c0b0c27a1fef57e1b924c53f4956bb50f028bd
- tree SHA-256. 1d437497ea21e05563fb160b16f2425f2a59a4e5523fd883a87dfffc870a8685
- evidence_after_deploy. After merged green CI and authorized rollout, retain the next sync summary with verified count above zero and falling lag, without stored text or real secret material. The owner handles any quarantined key under the existing secret rule.

## Objective

A stored record refused by secret screening blocks only its own key in recall and sync.

## Decision sources

`http_recall.rs::decode` already isolates unfinished rows. For a valid saved state, `envelope()` now flattens `Refusal` plus structural failures into one string. `lib.rs::validate` exposes `Refusal::Secret` before other validation; preserve its writer behavior.

Fetched main 43b11372 does not change the shared recall decoder or local-copy load path.

## State and ownership

Retain the typed validation refusal through `envelope`. In the valid saved-state arm, quarantine only `Refusal::Secret`; other validation and structural envelope errors remain fatal as before. Preserve the existing unfinished arm, key accounting, duplicate/orphan failures and pinned commit. Match the quarantined identity to consume its state before redaction. If `shows` accepts the composite key and writer-policy guard accepts its key-only projection, return only that key as non-finishable in the existing unfinished channel; otherwise use the existing anonymous count/sentinel. Do not screen or print untrusted rejected envelope content again. The second `Http::read_snapshot` writer-policy check continues to screen all saved and unfinished visible envelopes, and a valid anonymous sentinel is handled without weakening that policy.

## Call paths

`Http::read_snapshot` authorizes and publishes the filtered result; sync can verify unrelated records. `local_copy.rs::load` uses the same pinned decoder and cannot turn a quarantined record into a finished write. Reuse the same key blocking and shared view in readback.

- E1. HTTP recall and remember through writer and ordinary modes.
- E2. Local-copy persisted baseline load.

## Reuse

Reuse `Unfinished`, `shows`, `key_only`, `writer_privacy.rs::guard` and write-side `io.rs`/`readback.rs`. Log a fixed reason and screened key only.

## Tests

- X1. E1, changed. cargo target og_memory::http::unfinished_tests::an_unreadable_state_or_row_is_named_and_left_as_it_is. Asserts B1's observable result. Add one valid saved state with refused synthetic text and one valid record. Assert key-only output, same-key blocking and strict writer refusal. Add secret-shaped slug for anonymous counting under writer mode, no leaked text in stdout/stderr/diagnostics, and structural fatal controls.
- X2. E2, changed. cargo target og_memory::local_copy::tests::local_copy_uses_the_same_key_only_quarantine. Asserts B2's observable result. Construct a complete baseline at one pinned commit, then load it through the normal local-copy reader and prove the safe record is usable while quarantined content cannot become a saved write.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

No automatic remediation, payload disclosure or mutation of quarantined graph rows.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Good records verify, refused content is absent, safe key is named or anonymously counted, and writer validation remains strict. | X1 |
| B2 | E2 | Local copy retains the same safe subset and valid pinned baseline semantics. | X2 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
