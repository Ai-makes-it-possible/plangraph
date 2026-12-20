# OR-REGISTRY-RECONCILE-SUPERVISOR-RESTART

- plan_source. Keeper item `plangraph:OR-REGISTRY-RECONCILE-SUPERVISOR-RESTART`; slice 3 of `docs/specs/OR-REGISTRY-RECONCILE.md`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 90824c3ec9c6229280ab5e2713f83e179aef9555454b6ce540782cdc6705638c
- tree SHA-256. 67aad4c46b0cbb2a2cccade9771beb41223114af3b4f71ed04711aa2e9488305
- evidence_after_deploy. Record scoped replay, attempt identity and delay sequence for recovering and persistent failures and the final single review verdict or terminal failure.

## Objective

Recover in-flight gateway reviews without changing pinned input or spending a second retry budget. Prerequisites are OR-REGISTRY-RECONCILE slice 1 (merged PR #1441), OR-REGISTRY-RECONCILE-RUST-PLANNER and OR-REGISTRY-RECONCILE-RUST-DISPATCH. Rebase the exact write set after dispatch. For protected review-part and spawner-doc files, sequence after PR #1449's relevant tranches, including review-part baseline PRs #1432 and #1474 already merged. Confirm the current per-file PR owner before dispatch.

## Decision sources

- Classify an observed HTTP 503 on the admitted central gateway transport from the attempt's structured error event or the precise harness stderr diagnostic. Extend `rust/worker-core/src/outcome/markers.rs::structured` and `::text_marker` with a focused status extractor. Keep the existing generic provider class and return a separate typed restart reason from `review_run.rs` for the finish hook. Preserve precedence for a bound terminal verdict, cancellation, survivors, quota and auth. Generic provider unavailability, HTTP status mentioned in review prose and a 503 on a different transport do not establish a central restart.
- Retry the same admitted leg at delays of 1, 2 and 4 seconds using `rust/worker-core/src/review_run.rs::transport_backoff`. Three retries exhaust the budget in that lineage. Pinned attempts retain the typed terminal failure. When policy permits, fallthrough uses only the existing admitted alternatives. Reset-only errors retain the existing behavior.

## State and ownership

The supervisor owns the lineage before first dispatch. Bind the run and exact group, part index, manifest and patch digests, base and head, brief digest and input carrier. Put the new attachment codec and verification in the proposed `rust/pg-spawnd/src/review_restart_scope.rs` and keep the existing oversized run and retry modules to the integration edits in the tree. Use the existing private attempt state without duplicating raw patch bytes in durable records. When restarting, reload and rederive the scope, verify bytes and fail closed if any binding is absent or different. A legacy unscoped run can keep its current behavior but cannot claim a split restart with no verified manifest.

Record successor attempt ID, retry count and owner atomically before launch using the existing `review_retry.rs::advance` save/rollback boundary. On a crash replay the same attempt ID if its launch marker is absent and its binding is unchanged. Reconcile a present marker and avoid second dispatch. Use the existing group lock in `review_part_executor.rs::run` and leave an exhaustion record for collectors. Dry-run and cancelled attempts spend no new retries.

## Call paths

- `rust/pg-spawnd/src/runs.rs::Runs::start_prepared` already attaches a split dispatch before launch but passes no rich scope to the finish hook. Retain an owned manifest-bound dispatch in `review_retry.rs::hook_with_group` for `retry_transport` and `prepare`. Reattach through `review_part_scope.rs::attach` after isolation for both inline and isolated-file carriers.
- `review_part_launch.rs::start` persists the binding when establishing the reviewed part. On resume `review_part_state.rs::load` and `review_part_executor.rs::run` restore the same logical attempt, reconcile launch proof and apply the existing per-part ceiling. Same-leg transport retries count against the transport budget rather than minting per-part replacements. Keep the CLI's collector on the supervisor-owned outcome; ordinary CLI lineage recovery belongs to the parent's slice 4.

## Reuse

Reuse `review_run.rs::transport_backoff`, the normal launch admission and launch marker, `review_part_scope.rs::attach` and `review_retry.rs::advance`. Keep manifest digest and pinned patch production in the existing review scope code.

## Tests

- `central_restart_preserves_scope_across_supervised_attempts` drives the real socket spawn and finish hook against a fixture that emits the harness diagnostic after an in-flight request. Compare the exact patch and brief bytes for both carriers and assert the same manifest scope, fresh attempt ID and one terminal verdict. The base finish hook has only an optional index/path tuple and recognizes connection interruptions through text fragments.
- `central_restart_budget_is_durable_and_terminal_once` injects a restart between the record and launch marker and repeated 503s. Assert delay sequence, no extra successor after exhaustion, refusal on missing or changed scope, and one collected outcome. Include negative controls for unrelated transport, review prose, valid verdict, quota, auth, cancellation and connection reset. Freeze the fixture clock to exercise delays without sleeping.

## Non-goals

Ordinary CLI retry across run IDs, new gateway providers and proxy changes, altering seat quorum, and replacing the split planner are separate work.

## Acceptance

Build the candidate CLI using the repository build procedure and run the card test target with that binary available to the fixture. Check the sized tree after rebasing onto the dispatch checkpoint and the current review-part owner. Retain the test evidence for each carrier and terminal outcome.
