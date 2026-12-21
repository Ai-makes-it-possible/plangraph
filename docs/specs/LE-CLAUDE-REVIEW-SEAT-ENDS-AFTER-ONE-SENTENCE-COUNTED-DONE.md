# LE-CLAUDE-REVIEW-SEAT-ENDS-AFTER-ONE-SENTENCE-COUNTED-DONE

- plan_source. Supplied keeper digest for `plangraph:LE-CLAUDE-REVIEW-SEAT-ENDS-AFTER-ONE-SENTENCE-COUNTED-DONE`.
- base commit. `38e38aaee`.
- card SHA-256. 93303a21778346d208265dc5747ffe06a378aadcabba11091fd579d74038c8fb
- tree SHA-256. 85fc1b30ca32bfcf58b731cf896aa69a719f09376f04ddcb7659cafc19625f50
- evidence_after_deploy. On the next naturally empty pinned Claude seat, record failed no_verdict in agent status, the one same-leg retry and the run-end model mismatch field if applicable.

## Objective

Retry a pinned Claude review once on its admitted leg when usable HEAD and VERDICT evidence is missing.

## Decision sources

`rust/pg-spawnd/src/review_retry.rs::hook_with_group` already maps missing review evidence to failed/no_verdict and honors `no_fallthrough`. Its same-leg transport branch (`rust/pg-spawnd/src/review_retry.rs::retry_transport`) is different from a successful process exit lacking review evidence. The new retry is explicitly bound to the originally admitted pinned Claude leg. Preserve evidence rules already enforced by `rust/pg-spawnd/src/native_review_verdict.rs:16`.

### Open questions

- Q1. How should a same-leg retry denied by admission be reported? Default: retain first no_verdict and attach the retry refusal, with no extra attempt. Alternative: raise a seat-owner alert as well.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

The run supervisor keeps the exact head and original seat binding. Record the failed attempt, exit code, reason and witnessed mismatch before preparing the one replacement. Use a durable attempt marker so restart, cancel and duplicate completions cannot spend the retry twice. A second empty attempt finishes failed; a valid replacement produces the normal receipt. Quota, cancellation, transport and confirmed model mismatch retain their established treatment and evidence gates.

## Call paths

Finish a real pinned review through the same hook used by run status. After final text classification, reserve and start at most one same-leg attempt using the current prepare path. A no-fallthrough pin still bars changing legs. Publish served_model_mismatch from the witnessed attempt in the normal end line using the fields already carried by `rust/pg-spawnd/src/runs.rs:712`. Preserve checkout ownership until the previous process group has stopped.

## Reuse

Use the shared answer/verdict parser and the current attempt preparation and cleanup. Keep native/ordinary terminal classification consistent and add a focused retry policy module and a separate regression module declared by the existing retry file.

## Tests

- E1 · new · `rust/pg-spawnd/src/review_no_verdict_retry_tests.rs` · `pinned_claude_empty_text_fails_and_retries_same_leg_once`. Replay a one-sentence final Claude stream through completion and two empty attempts. Assert first attempt failed/no_verdict and a durable same-leg retry; second attempt ends failed without further spawn.
- B1 · new · `rust/pg-spawnd/src/review_no_verdict_retry_tests.rs` · `pinned_claude_valid_review_finishes_and_end_line_names_mismatch`. Assert real exact HEAD and valid VERDICT complete without retry. Separately inject a witnessed model mismatch and check the run-end field and ordinary inadmissibility.

## Non-goals

Preserve exact-head acceptance, family fallback on paths without the explicit pin and the global limits on retries.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Replace the equivalent inline branch with the module call to keep the oversized retry owner from growing.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
