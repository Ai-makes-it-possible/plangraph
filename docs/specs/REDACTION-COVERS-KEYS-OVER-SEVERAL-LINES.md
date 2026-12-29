# REDACTION-COVERS-KEYS-OVER-SEVERAL-LINES

- plan_source. Operator-supplied item plangraph:REDACTION-COVERS-KEYS-OVER-SEVERAL-LINES in the spec-af-2 brief (priority 9, high review). SHA-256 d998772c841ff77fd185172054334423440abd50b09897db589e168751b10aae (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 3cfe78c0f37785ce3e0de9e88f40108cf86dde2ed4e035feea4a0889ed6d6fd0
- tree SHA-256. a33b0c8e97a7e23472a332122be5de6e2a42963f4f13a4747519d845684835e0
- evidence_after_deploy. Verify deployed paths using invented values only and record one passing synthetic case per sink.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Mask complete multiline credentials before logs, run reports and findings can split or shorten them.

## Decision sources

`rust/worker-core/src/redact.rs::redact` and `redacted_tail` already handle complete inputs. `run/capture.rs::pump` currently scrubs separate chunks of complete lines. `rust/pg-spawnd/src/adapter.rs`, `launch.rs`, `keeper_policy/refresh_preview.rs` and `oversight/checks/units.rs::normalize` still split or flatten some diagnostics before redaction. The review branch at `3cfa37960` is absent from this clone. Read its diff and remaining HIGH findings if made available before implementation, and use the regressions below on the pinned base.

## State and ownership

Use one core multiline recognizer for whole text and per-stream capture. Match PEM delimiters by label, discard the body through the matching END and suppress any unterminated body through EOF. Mask recognized assigned values continued by an opening quote or trailing backslash with the existing assignment rules. Keep per-stream framing separate so interleaved stdout and stderr cannot end each other's open value. Bound buffering by retaining parser and delimiter state, discarding protected body bytes as consumed. Whole-text callers scrub before trimming, folding or tailing. Keep structured placement refusal fields readable and retain the ten-warning rule with a fixture where a protected body has multiple lines.

## Call paths

- E1. `redact.rs::redact` → adapter refusal, launch refusal, Keeper refresh diagnostic and unit finding.
- E2. `run/capture.rs::pump` → streaming scrubber before log and events publication.

## Reuse

Extend `redact_wrapped.rs`, `run/scrub.rs` and existing sink tests. Use invented fixtures that preserve text before and after the protected block.

## Tests

- X1. E1, changed. cargo target pg-spawnd::launch_tests::placement_refusal_survives_multiline_redaction_in_launch_and_adapter. Asserts B1's result. Exercise both sinks with a ten-line block, an unterminated block, quote and backslash continuations, and unchanged reason.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::daemon_tests::refresh_errors_redact_before_flattening. Asserts B1's result. Verify no body reaches the printed refresh diagnostic.
- X3. E1, changed. cargo target plangraph-cli::oversight::checks::units_tests::multiline_unit_redaction_keeps_the_ten_warning_threshold. Asserts B1's result. Exercise both complete and unterminated bodies through the journal consumer.
- X4. E2, changed. cargo target pg_worker_core::run::capture::capture_discards_a_made_up_credential_across_reads. Asserts B2's result. Split BEGIN, END and continuation syntax across chunks, interleave streams and test EOF. Assert preserved surrounding text and absence of the protected bytes from both outputs.

## Non-goals

Changes to which ordinary prose counts as a credential belong to LE-SPAWN-PROMPT-PROSE-REDACTED-AFTER-KEY-COLON.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | All four whole-text callers preserve surrounding diagnostics, refusal meaning and warning count while masking the full value. | X1 X2 X3 |
| B2 | E2 | Capture never emits partial protected content across reads or at EOF. | X4 |

The card's check command passes.
