# LE-SEAT-BRIEF-FILLED-AND-READ-ONLY-SEARCH

- plan_source. Supplied keeper item plangraph:LE-SEAT-BRIEF-FILLED-AND-READ-ONLY-SEARCH, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. bc891b36a9f98e0ccd1411a7bf63a5ff186db87dd8997797c19eb2dc824325b6
- tree SHA-256. 4366168f711243e4d5ad9363af392518f837ad00a5ffc99c41cc4b98470ba985
- evidence_after_deploy. Deploy with the review launch binary and observe one successful bounded review search on a supported seat.

## Objective

Refuse unresolved review fields before launch and give review seats bounded read-only source search.

## Decision sources

Lesson A39 requires a launch refusal and read-only source search. rust/pg-spawnd/src/batch_writer_brief.rs::ensure_expanded currently misses embedded tokens. rust/pg-spawnd/src/cli_review.rs::prepare checks the native CLI path. rust/pg-spawnd/src/cli_review_checkout.rs::isolate gives an agy child broad command permission in a disposable checkout. src/plangraph/spawner/opencode_isolation.py:268–294 is the frozen OpenCode reference for read, grep and list plus shell filtering. Its shell allowlist already includes git show and leaves git grep to this change. Extend the authorized Rust read-tool policy from docs/specs/LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS.md after it lands, with a single review search profile.

## State and ownership

The tool-policy owner supplies one attempt-bound, checkout-scoped Rust capability for search. This item owns the policy extension and wiring in the common prompt and agy permission boundary. R6 owns lease allocation, lifecycle and test receipts and calls into the same review profile. Each unexpanded template field fails before approving a process. Validate declared fields before raw source and findings are appended. The command boundary permits only structured bounded search in the verified checkout and keeps existing bounded test permission distinct.

## Call paths

- E1. Add the existing validator to the common boundary in rust/pg-spawnd/src/prompt.rs::prepare_transport, reached from regular, split and fallback launches. Extend rust/pg-spawnd/src/batch_writer_brief.rs::ensure_expanded for embedded unresolved declared fields and preserve literal variables in the source.

- E2. The existing Rust read-tool policy gains grep, git grep and git show for the exact admitted checkout. Use the one owner configured operation in rust/pg-spawnd/src/cli_review_checkout.rs::isolate. Review search runs with the admitted root and bounded output, and write operations remain refused. Verify the already-approved bounded-test transport separately.

## Reuse

Use the frozen OpenCode policy as a behavioral reference, including the existing read and test separation. Reuse the code-navigation spec’s planned Rust policy file and namespace. This card waits for that prerequisite and extends its implementation instead of introducing a second command broker. Use rust/pg-spawnd/src/cli_review_checkout.rs::verify_completion to preserve head binding.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target pg-spawnd::cli_review::tests::unfilled_item_key_is_refused_before_seat_spawn. Asserts B1's observable. New test in rust/pg-spawnd/src/cli_review_tests.rs. Drive first and fallback prompt transport with an unresolved item_key embedded in a declared field and prove no child. A fully resolved field and a literal variable in the appended source pass the template gate.
- X2. E2, changed. cargo target agy_review_spawn::review_seat_can_search_checkout_but_cannot_write. Asserts B2's observable. New test in rust/pg-spawnd/tests/agy_review_spawn.rs. Use the selected tools-enabled fixture through the shared review policy. Verify all three searches run inside the checkout and a representative write is refused.

## Non-goals

Keep ordinary shell access, repository mutations, external path browsing and routing-policy changes out of this slice. Retain the existing bounded test route contract.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | No child from an unresolved brief. | X1 |
| B2 | E2 | All three searches run through the selected tools-mode permission boundary and a write is denied. | X2 |

Run the card’s check command: `for selected in 'binary(=pg-spawnd) & test(=cli_review::tests::unfilled_item_key_is_refused_before_seat_spawn)' 'binary(=agy_review_spawn) & test(=review_seat_can_search_checkout_but_cannot_write)'; do cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-spawnd -E "$selected" || exit $?; done`.

## Prerequisites for dispatch

Wait for plangraph:LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS to land the shared policy file and its canonical mapping to docs/SPAWNER.md. The source-to-target rule is already planned at docs/specs/LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS.tree.tsv:62. Check that both exist in the implementation base before dispatch. The E2 tree row is changed relative to that prerequisite. The navigation slice alone creates the file. Extend the existing policy in place and update the mapped docs/SPAWNER.md page with the bounded review-search profile.

## Open questions

- Q1. Which approved tools-mode adapters can consume the shared review profile at rollout? A (default) Start with the base agy test path and the common Rust prompt boundary, then add only confirmed consumers via R6. B Add another adapter after the tool-policy owner proves equivalent root and read-only enforcement and its file scope is reviewed.
