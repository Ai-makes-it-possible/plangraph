# LE-REVIEW-PASS-ANSWER-WITHOUT-FILES-READ-LINE-FAILS-THE-SEAT

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-PASS-ANSWER-WITHOUT-FILES-READ-LINE-FAILS-THE-SEAT, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections bcdd32b121784d055a513801130aedb8298195f0875e875228f3029803d03baf.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. f61ae76a6143d2d06a5d0aae1655160dba02aed206993a587d7438c862a4cdeb
- tree SHA-256. 6d9e825fc6764b05bd4a172fd9a2718849ab42265f026869d9876968aa5670f5
- evidence_after_deploy. No host deploy probe specified. Require green CI and the ordinary independent review receipt.

## Objective

Request the missing FILES READ declaration once in the existing review session before enforcing the same verdict gate.

## Decision sources

D-7027 requires a pass with a valid file declaration. `rust/plangraph-cli/src/review.rs:231` already requests FILES READ in prose. The following exact-lines block at `rust/plangraph-cli/src/review.rs:232` requires HEAD, TEST-GAMING and VERDICT. The change makes FILES READ the first line of that formal four-line block for counted seats and preserves the order of the other three. At base, `rust/pg-spawnd/src/review_retry.rs::hook_with_group` records the weak acceptance without a same-session repair. Admit repair only if the preceding response is an otherwise valid exact-head pass, the sole evidence defect is the missing declaration, and the owning harness has a bound and verified session for that run.

## State and ownership

Persist the original answer, normalized verdict, head, attempt, owning session and consumed repair budget before resume. Keep the same lease and admitted reviewer. Record continuation status and both turn costs. A crash after the budget is consumed must reconcile existing evidence or fail closed. Combine the original answer with only a validated declaration from the continuation, then run the full gate again. A newly declared verdict may only repeat the original normalized pass.

Hard dependency: land LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION first, then refresh the write and read sets to the implemented continuation interface. This item can share that adapter without sharing the predecessor's new-round identity. Keep repair once within the original attempt.

Use the Rust ITEM CONTEXT launch seam after the brief-context item lands if the two implementation windows overlap. The FILES READ requirement is in its own final response-contract block and is independent of the preceding item-context contents.

## Call paths

- E1. Use a common Rust formatter for the final counted-review response contract. Render it from the standalone CLI and native writer, and enforce its presence at the shared Rust prepared-launch boundary used by selected, part and retry paths. The first of the four trailing required lines is FILES READ, then HEAD, TEST-GAMING and VERDICT. Keep candidate SHA and applicable test-gaming requirements. Put the shared formatter in `rust/worker-core/src/review_response_contract.rs` and call it from both crates. Format strings may use a path placeholder in the prompt; the actual verdict requires a valid file declaration.

- E2. Depend on the landed session capture and harness continuation interface from `docs/specs/LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION.md`. Use its verified attempt session identity and adapter resume operation under the same review run, original checkout lease and authorized budget. This new reason travels via the current review's completion hook before generic no-verdict fallthrough. A failed resume records `no_verdict: files_read_missing`. Do not add an independent session decoder, resume command or alternate-provider attempt.

## Reuse

Use `rust/worker-core/src/review_text.rs::classify_answer` and the existing exact-head and file-scope validation. Coordinate saved session identity and harness continuation with `docs/specs/LE-REVIEW-ROUND-STARTS-NEW-REVIEWER-SESSION.md`. This item repairs evidence within one run, whereas that spec owns a subsequent review round.

## Tests

- X1. E1, changed. cargo target review_files_read::review_prompt_tail_requires_files_read. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_files_read.rs` (new). Capture the actual admitted prompt for Hydrogen and a second harness, including a caller-supplied CLI-style prompt. Assert the final exact-lines block has four required lines in order, with FILES READ inside that block as line one. A prose-only FILES READ request, an earlier decorative block and the old three-line tail fail.

- X2. E2, changed. cargo target review_files_read::pass_with_missing_files_read_resumes_once_and_revalidates. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_files_read.rs` (new). Use the prerequisite's same-session Hydrogen adapter through real dispatch. Assert pass with a valid list, failure with a missing list, mismatch or changed verdict, one persistent resume budget and the recorded usage.

## Non-goals

A pass without validated declared files remains uncountable. Complete answers consume no continuation budget.

## Open questions

- Q1. Does the resumed response need to echo the verdict? A. Accept a valid declaration alone and retain the original verdict, rejecting a different echo. B. Require both declaration and identical verdict. Default A matches the one-line reply instruction.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The saved exact-lines block requires FILES READ on its first line, followed by HEAD, TEST-GAMING and VERDICT. | X1 |
| B2 | E2 | A Hydrogen-shaped pass counts only after a valid same-session declaration. Missing or changed verdict evidence remains failed. | X2 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry.

For each new source pattern, `docs-map.d/<fragment>.map` denotes the canonical path computed by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Expand this placeholder to real paths on the implementation card before dispatch. Map `rust/pg-spawnd/src/review_files_read.rs`, `rust/pg-spawnd/tests/review_files_read.rs`, `rust/worker-core/src/review_response_contract.rs` to `docs/SPAWNER.md` through this card's spawner-area fragment.

Use the scoped documentation fragments listed in the card. For any other mapped page already near or over its budget, replace the relevant prose in place within its verified budget. Keep shared documentation edits out of parallel implementation branches.
