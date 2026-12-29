# REDACTION-COVERS-KEYS-OVER-SEVERAL-LINES

- plan_source. Operator-supplied item plangraph:REDACTION-COVERS-KEYS-OVER-SEVERAL-LINES in the spec-af-2 brief (priority 9, high review). SHA-256 d998772c841ff77fd185172054334423440abd50b09897db589e168751b10aae (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 548fc9b1474e3e67ea0b7a0f55d6af5188377399c33896e82be9a94a0ca179bc
- tree SHA-256. e48bb16603d7e911d8a2b022346490cab41cf5decd5a5f7e1ea5a134d8aa7474
- evidence_after_deploy. Verify deployed paths using invented values only and record one passing synthetic case per sink.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Mask complete multiline credentials before logs, run reports and findings can split or shorten them.

## Decision sources

`rust/worker-core/src/redact.rs::redact` and `redacted_tail` handle complete inputs. `run/capture.rs::pump` scrubs separate chunks of complete lines. `refresh_preview.rs` has a separate captured-stderr loop that redacts each retained line after splitting. `units.rs` and `units/keeper_journal.rs::Reader::line` receive journal rows individually. `stall_capture.rs::Capture` already suppresses PEM bodies over repeated reads with a bounded tail buffer.

## State and ownership

Use one core multiline recognizer for whole text and per-stream capture. Match PEM delimiters by label, discard the body through the matching END and suppress any unterminated body through EOF. Mask recognized assigned values continued by an opening quote or trailing backslash with the existing assignment rules. Keep per-stream framing separate so interleaved stdout and stderr cannot end each other's open value. Bound buffering by retaining parser and delimiter state, discarding protected body bytes as consumed. Whole-text callers scrub before trimming, folding or tailing. In the unit warning and Keeper journal readers maintain one recognizer per unit and ordered journal stream over all rows, including body rows that would otherwise be filtered by warning text. Scrub before traceback detection, normalization, counting or embedding text in findings. Drop suppressed body rows from warning counts. An unterminated block stays suppressed through the end of that stream. Keep structured placement refusal fields readable and retain the ten-warning rule.

## Call paths

- E1. `redact.rs::redact` → adapter refusal, launch refusal, Keeper refresh diagnostic and unit finding.
- E2. `run/capture.rs::pump` → streaming scrubber before log and events publication.

## Reuse

Extend `redact_wrapped.rs` and `run/scrub.rs`. Move the PEM recognition and cross-read state from `stall_capture.rs` into the shared recognizer. Preserve its bounded tail and behavior with redaction disabled. Keep framing with the callers. Use invented fixtures that preserve text before and after the protected block.

## Tests

- X1. E1, changed. cargo target pg-spawnd::launch::tests::placement_refusal_survives_multiline_redaction_in_launch_and_adapter. Asserts B1's result. Exercise both sinks with a ten-line block, an unterminated block, quote and backslash continuations, and unchanged reason.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::daemon::tests::captured_refresh_stderr_redacts_across_lines. Asserts B1's result. Extract the captured-stderr print loop in `refresh_preview.rs` as a helper that scrubs the complete buffer before splitting and filtering routine lines. Call that helper from the production loop and the test. Assert that body lines emitted by the old loop are absent and ordinary diagnostic lines remain.
- X3. E1, changed. cargo target plangraph-cli::oversight::checks::units_tests::multiline_unit_redaction_keeps_the_ten_warning_threshold. Asserts B1's result. Exercise both complete and unterminated bodies split over journal rows through each consumer, including the raw-text Keeper finding. Assert both the count and the absence of protected lines.
- X4. E2, changed. cargo target pg_worker_core::run::capture_tests::capture_discards_a_made_up_credential_across_reads. Asserts B2's result. Split BEGIN, END and continuation syntax across chunks, interleave streams and test EOF. Assert preserved surrounding text and absence of the protected bytes from both outputs.
- X5. E2, changed. cargo target pg_worker_core::stall::stall_capture::tests::stall_tail_suppresses_delimiters_split_across_reads. Asserts B2's result. Drive the stall capture push and finish boundary with a split footer, an unterminated block, and the redaction-disabled control.

## Non-goals

Changes to which ordinary prose counts as a credential belong to LE-SPAWN-PROMPT-PROSE-REDACTED-AFTER-KEY-COLON.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | All four whole-text callers preserve surrounding diagnostics, refusal meaning and warning count while masking the full value. | X1 X2 X3 |
| B2 | E2 | Capture never emits partial protected content across reads or at EOF. | X4 X5 |

The card's check command passes.
