# LE-CLAUDE-REVIEW-SEAT-ENDS-AFTER-ONE-SENTENCE-COUNTED-DONE

- plan_source. Supplied keeper digest for `plangraph:LE-CLAUDE-REVIEW-SEAT-ENDS-AFTER-ONE-SENTENCE-COUNTED-DONE`.
- base commit. `38e38aaee`.
- card SHA-256. 93303a21778346d208265dc5747ffe06a378aadcabba11091fd579d74038c8fb
- tree SHA-256. 85fc1b30ca32bfcf58b731cf896aa69a719f09376f04ddcb7659cafc19625f50
- evidence_after_deploy. On the next naturally empty pinned Claude seat, record failed no_verdict in agent status, the one same-leg retry and the run-end model mismatch field if applicable.

## Objective

Retry a pinned Claude review once on its admitted leg when usable HEAD and VERDICT evidence is missing.

## Decision sources

`rust/pg-spawnd/src/review_retry.rs::hook_with_group` already labels missing review evidence and transitions to Failed in its terminal path. Before that terminal transition, `rust/pg-spawnd/src/review_retry.rs:74` can record the no-verdict result after the attempt has been passed to the finalizer as Completed. Use one classification before attempt finalization. Keep the transport retry budget separate. A denied same-leg replacement retains the original failure plus a bounded refusal reason. Preserve the established verdict obligations in `rust/pg-spawnd/src/native_review_verdict.rs:16`.

## State and ownership

The run supervisor keeps the exact head and original seat binding. Record the failed attempt, exit code, reason and witnessed mismatch before preparing the one replacement. Use a durable attempt marker so restart, cancel and duplicate completions cannot spend the retry twice. A second empty attempt finishes failed; a valid replacement produces the normal receipt. Quota, cancellation, transport and confirmed model mismatch retain their established treatment and evidence gates.

## Call paths

Use the existing completion hook and its verdict parser. Move the pinned Claude missing-verdict classification before `rust/pg-spawnd/src/runs.rs::finish_with_allowlist` records the attempt outcome. Pass it `Status::Failed` with exit 6 and `no_verdict` for an otherwise completed attempt with no admissible review. Reserve one same-leg replacement only after the failed attempt is recorded and the previous group has stopped. Keep the run under supervision during the retry. If unavailable or exhausted, publish terminal `Failed` before status readers can observe completion. Preserve the model mismatch witness in the run-end record (`rust/pg-spawnd/src/runs.rs:712`).

## Reuse

Use the shared answer/verdict parser and the current attempt preparation and cleanup. Keep native/ordinary terminal classification consistent and add a focused retry policy module and a separate regression module declared by the existing retry file.

## Tests

- E1 · new · `rust/pg-spawnd/src/review_no_verdict_retry_tests.rs` · `pinned_claude_empty_text_fails_and_retries_same_leg_once`. Replay a one-sentence final Claude stream through completion and two empty attempts. Assert first attempt failed/no_verdict and a durable same-leg retry; second attempt ends failed without further spawn.
- B1 · new · `rust/pg-spawnd/src/review_no_verdict_retry_tests.rs` · `pinned_claude_valid_review_finishes_and_end_line_names_mismatch`. Assert real exact HEAD and valid VERDICT complete without retry. Separately inject a witnessed model mismatch and check the run-end field and ordinary inadmissibility.

## Non-goals

Preserve exact-head acceptance, family fallback on paths without the explicit pin and the global limits on retries.

## Acceptance

Run the card check. The terminal attempt record and public agent status must both report failure when the retry exhausts. Extract the pinned-seat classification and preparation from the existing completion flow to keep the oversized retry owner from growing.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
