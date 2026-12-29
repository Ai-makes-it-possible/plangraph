# FLEET-WRITER-CAP-AND-TOKEN-BUDGET-AT-THE-KEEPER-CLAIM

- plan_source. Operator-supplied item title in the spec-af-2 brief (priority 9, high review). SHA-256 915a9afa95d769765995b2c955f5ca5214860409f0d2a4d327d358cc2e87a932 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 5dd98719889f533e6253d890395c804399605b28a6ccdd4ca1a0e4162174bd00
- tree SHA-256. aa459008290b5f2e2a01c6f3c3779a94d41f88ec19add824a6577ebe5918585b
- evidence_after_deploy. After authorized deployment, publish 24 hours of refusal counts for fleet_cap and token_budget, observed occupancy, and reserved versus used tokens. Record the settings and measurement interval in an EXPERIMENT row.

## Dispatch prerequisites

- Operator question Q-WRITER-CAP
- Held at dispatch true

## Objective

Reserve fleet writer slots and hourly token allowance atomically in the Keeper claim transaction.

## Decision sources

`src/plangraph/keeper/store_verbs.py::_commit_claim` runs inside the transaction for both single and batch claims. `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate.rs::commit` already wraps it in Rust. `7be633650` supplied related specs. Feeder PR #1809 overlaps `feeder/workflow/claims.rs::claim_batch`. Coordinate on its landed claim contract.

## State and ownership

Scope accounting to writer launches, with an authenticated writer-claim intent for individual and roster claims. Bind one stable reservation ID to the launch and its granted epochs so a batch takes one writer slot and retries consume nothing extra. Reserve the configured estimate before any roster claim commits. Reuse terminal attempt usage in the rolling hour, add outstanding reservations once and reconcile atomically on terminal receipt, confirmed release or expiry. Unknown metering under enabled policy refuses new budgeted claims. Slot refusal precedes token refusal and reports used and limit. Preserve existing response shapes for unrelated claim roles, require the writer intent on writer entry paths, and leave capacity checks disabled when their settings are absent. Configuration changes need an EXPERIMENT decision with a before/after window and metrics.

## Call paths

- E1. Keeper single and batch writer claim → Rust wrapper around `_commit_claim` in the existing write transaction.
- E2. `rust/plangraph-cli/src/feeder/workflow/claims.rs::claim_batch` surfaces Keeper's refusal and current count.

## Reuse

Reuse Keeper lease epochs, existing run/attempt identities and its retryable-write receipts. Remove the feeder's corresponding limit enforcement when Keeper authority is enabled. Placement limits remain a separate check.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target keeper_merge_refresh::prerequisites::two_writers_cannot_reserve_the_last_fleet_slot. Asserts B1's result. Use two independent Keeper clients and assert one admission, one fleet_cap, one reserved slot, and no duplicate on replay.
- X2. E1, changed. cargo target keeper_merge_refresh::prerequisites::keeper_reserves_and_reconciles_hourly_writer_tokens. Asserts B1's result. Exercise token_budget, window boundary, cancelled or expired grants, partial roster failure and a terminal attempt counted once.
- X3. E2, changed. cargo target feeder::feeder_batches::writer_claim_reports_keeper_fleet_limit_without_starting. Asserts B2's result. Stub the Keeper refusal and assert the same code and count reach the decision row.

## Non-goals

Changing host placement, extending lease time, and choosing live token spend belong outside implementation.

## Open questions

Choose the initial rollout configuration. Option A, the proposed default, is a six-writer experiment with the owner supplying a finite hourly token ceiling for the rollout. Option B is to retain current limits and defer enforcement until an experiment ceiling and cap are authorized. The implementation can be exercised with synthetic values. Enabling enforcement on live Keeper requires the recorded owner decision.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The claim writer enforces both configured bounds, durably and atomically. | X1 X2 |
| B2 | E2 | The feeder reports the Keeper result and starts no refused writer. | X3 |

The card's check command passes.
