# CI-TRAIN-REDS-FOUND-BEFORE-CI

- plan_source. Supplied keeper digest for `plangraph:CI-TRAIN-REDS-FOUND-BEFORE-CI`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `10eb449e938a2e888797056c06180befbccb47bfa568d45c5ee4893e4cc3c05c`.
- tree SHA-256. `14e63ff6e81c41c44ee2398d608130378e484c78dde8d29f8ff38ed5f9d8941a`.
- evidence_after_deploy. Record the latest ten historical candidate identities, cause-to-check mapping, and preflight receipt for a production queue candidate with matching main and head. Use the D-7264 receipt as historical evidence.

## Objective

Require exact-candidate replay of recent CI failure causes before an independent batch pull request enters the merge queue.

## Decision sources

D-7208 supplies the CI speed objective. D-7264 records merged historical implementation from PR #1450. At the pinned base, `rust/plangraph-cli/src/land/join_regressions.rs::run` runs a fixed inventory and `run_recorded` replays known prior test identities. `rust/plangraph-cli/src/land/tick_push.rs::require_push_receipt` guards a legacy train publish. D-7267 and `AGENTS.md:45` move new work through individual PRs into main and the GitHub merge queue. The remaining work is to carry the regression gate into that candidate path.

## State and ownership

Build the history input from the ten distinct historical candidate heads, using run, attempt, job, workflow revision and observed error as provenance. Deduplicate repeated causes while preserving every affected run. Store the nested selector inventory alongside `join-regressions.toml`. Bind the candidate receipt to PR head, comparison base, tested tree and inventory digest, using existing fast-check receipts. A rebase, changed head, replaced inventory or missing baseline invalidates a prior receipt. The queue owner sees a blocked, actionable result with the failing IDs. A failed run keeps no green receipt.

## Call paths

Extend the merge-candidate fast-check plan and verifier in `rust/plangraph-cli/src/fast_check_lane_gate.rs`. Execute on the exact candidate checkout, prior recorded selectors first, then the fixed inventory in one bounded budget. Cover routing argv and quota lists with routing fixtures and broken hooks with the hook invocation fixture. Verify missing Rust input with input inventory, the required skill phrase with the existing skill checks, and event hashing with the event fixture. Run the existing Cargo pool suite for pool assertions and the real Postgres source selected through the existing runner for locking checks. Record precise selectors when investigating the ten candidates, retaining unavailable historical IDs as explicit gaps. Require exact Rust selector cardinality and refuse missing required cases, including removed test selectors without named Rust replacements. The queue entry uses the existing candidate gate result. Preserve the initial production PR CI trigger and required GitHub merge-group checks.

## Reuse

Share `join_regressions::run_recorded`, `ci_watch/train_reds.rs`, the current affected selector and fast-check receipt verifier. The shipped replay rules and ten-red window are documented in `docs/landing-train/CI-TRAIN-REDS-FOUND-BEFORE-CI.md`. Keep existing retained Python checks read-only under D-7207. Use leased build resources for Rust checks.

## Tests

`queue_candidate_replays_recent_reds_before_admission` drives the ordinary candidate fast-check entry with a fake prior CI attempt and exact base and head. Make a previously failed check red and assert no receipt. Verify rejection of a zero-match Rust selector and a moved-base receipt. A recovered candidate yields a green receipt with exact selectors and IDs. Keep the existing joined regressions tests.

## Non-goals

Reintroducing alpha or beta trains, a second full hosted CI run, preemptive cancellation changes or weakening required merge-group checks.

## Acceptance

Run the card checks. For an authorized production PR, attach the cause inventory and show that its fresh candidate receipt covers all retained causes before queue admission, with no preflight bypass or additional CI dispatch.
