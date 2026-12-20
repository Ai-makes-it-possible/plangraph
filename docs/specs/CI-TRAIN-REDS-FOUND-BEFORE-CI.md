# CI-TRAIN-REDS-FOUND-BEFORE-CI

- plan_source. Supplied keeper digest for `plangraph:CI-TRAIN-REDS-FOUND-BEFORE-CI`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `d1b8c42c9492494b9ad259ba57065175cca5b6fbb8ffa7fc42c90dcc3207443c`.
- tree SHA-256. `b20fccd7f4b8bc5229a28f6f99d537d58c5e3d6a32a56716a0af46ddcea78505`.
- evidence_after_deploy. Record the latest ten historical candidate identities, cause-to-check mapping, and preflight receipt for a production queue candidate with matching main and head. Use the D-7264 receipt as historical evidence.

## Objective

Require exact-candidate replay of recent CI failure causes before an independent batch pull request enters the merge queue.

## Decision sources

D-7208 supplies the CI speed objective. D-7264 records merged historical implementation from PR #1450. At the pinned base, `rust/plangraph-cli/src/land/join_regressions.rs::run` runs a fixed inventory and `run_recorded` replays known prior test identities. `rust/plangraph-cli/src/land/tick_push.rs::require_push_receipt` guards a legacy train publish. D-7267 and `AGENTS.md:45` move new work through individual PRs into main and the GitHub merge queue. The remaining work is to carry the regression gate into that candidate path.

## State and ownership

CI Watch owns the dynamic data in its existing `ci-watch/reruns.json` store under the plangraph state root. Add a defaulted, repository-keyed `candidate_failures` member to `rust/plangraph-cli/src/ci_watch/mod.rs::Reruns`. Each repository row has `schema: 1`, `observed_through`, `complete` and up to ten distinct failed candidate heads ordered by newest observed failed attempt. Each head retains comparison ref, run ID, attempt, job ID, workflow revision, observed failure class and canonical selector when available. Deduplicate keys by candidate head/run/attempt/job/selector. Retry attempts update the same head entry. Include legacy train and current same-repository main-bound batch or attributable merge-group failures. Legacy headless `train_failures` remains readable for train replay. Bootstrap candidate history through CI Watch's read-only GitHub observations and publish using its existing lock and atomic state write. Refresh on each ordinary non-dry CI Watch pass. Publish incomplete observations explicitly and retain the preceding verified rows if an API or job log is unavailable. A successful initial inventory with no failures may produce a verified empty list.

Keep the fixed cause-to-selector mapping in `rust/plangraph-cli/src/land/join-regressions.toml`. At preparation select and freeze the same repository's verified history and that fixed mapping from the comparison base. Canonicalize the replay selector list and provenance in stable order and bind its SHA-256 as `regression_plan_sha256`. Exclude observation timestamps and refresh counters from this digest. Deduplicate checks with identical selectors while retaining all contributing run identities. A missing or incomplete history is a diagnosed preflight refusal. A failed check keeps no green receipt.

## Call paths

Plan in `rust/plangraph-cli/src/fast_check_lane_gate.rs` and pass the frozen replay plan through `fast_check_worktree.rs` to the owned candidate checkout and receipt settlement. Execute prior recorded selectors first, then the fixed inventory, then the existing candidate commands in the same check budget. Cover routing argv and quota lists with routing fixtures and broken hooks with the hook invocation fixture. Verify missing Rust input with input inventory, the required skill phrase with the skill checks, and event hashing with the event fixture. Use the Cargo pool suite and real Postgres source for the pool and lock regressions. Retain unavailable historical IDs as explicit gaps and refuse any required selector without a named runnable replacement. Require exact Rust selector cardinality.

Add `candidate/regression-replay` to the exact labels in `rust/worker-core/src/fast_check_stamp/landing_gate/candidate.rs::COMMANDS`. Its execution uses the frozen plan through the Rust runner. Bind the digest in `Candidate::publish` and validate exactly one well-formed digest row in `candidate::require_green` alongside exact PR head, main and merged tree. Keep the shared `landing_gate.rs::matches_gate` label/exit validation. At queue verification, recompute the expected digest from the same comparison-base mapping and latest complete CI Watch selection. A changed selection, missing digest, missing or duplicate replay label, or changed main requires a new receipt. Preserve the initial production PR CI and required merge-group checks.

## Reuse

Share `join_regressions::run_recorded`, `ci_watch/train_reds.rs`, the current affected selector and fast-check receipt verifier. The shipped replay rules and ten-red window are documented in `docs/landing-train/CI-TRAIN-REDS-FOUND-BEFORE-CI.md`. Keep existing retained Python checks read-only under D-7207. Use leased build resources for Rust checks.

## Tests

`queue_candidate_replays_recent_reds_before_admission` drives the ordinary candidate command with a fake prior CI attempt and exact base and head. Make a previously failed check red and assert no green receipt. Verify rejection of zero-match selection, a moved base, a pre-change receipt and a changed history digest. A recovered candidate yields a green receipt with the complete replay and workspace check labels. In `ci_watch/train_reds_tests.rs`, exercise duplicate retries, ordering across ten candidate heads, repo isolation and partial refresh retention. Keep the existing joined regressions tests.

## Non-goals

Reintroducing alpha or beta trains, a second full hosted CI run, preemptive cancellation changes or weakening required merge-group checks.

## Acceptance

Run the card checks. For an authorized production PR, attach the cause inventory and show that its fresh candidate receipt covers all retained causes before queue admission, with no preflight bypass or additional CI dispatch.
