# FLEET-WRITER-CAP-AND-TOKEN-BUDGET-AT-THE-KEEPER-CLAIM

**Dispatch held.** Q-WRITER-CAP requires an owner-approved live cap and hourly token ceiling.

- plan_source. Operator-supplied item title in the spec-af-2 brief (priority 9, high review). SHA-256 915a9afa95d769765995b2c955f5ca5214860409f0d2a4d327d358cc2e87a932 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 1b959aa44cede419735d2375c824495834a7a263e05c8a71e76e960ca09fcec2
- tree SHA-256. e28c9f665c4ebba0f23f6e60ecf67936b86792d3aef8db02d0973faeeea2aef6
- evidence_after_deploy. After authorized deployment, publish 24 hours of refusal counts for fleet_cap and token_budget, observed occupancy, and reserved versus used tokens. Record the settings and measurement interval in an EXPERIMENT row.

## Dispatch prerequisites

- Operator question Q-WRITER-CAP
- Held at dispatch true

## Objective

Reserve fleet writer slots and hourly token allowance atomically in the Keeper claim transaction.

## Decision sources

`src/plangraph/keeper/store_verbs.py::_commit_claim` runs inside the transaction for both single and batch claims. `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate.rs::commit` already wraps it in Rust. `7be633650` supplied related specs. Feeder PR #1809 overlaps the claim path. Apply the contract at `feeder/workflow/claims.rs::claim_batch` and `feeder/adapters/launching.rs::Launch::claim` as they exist after that PR. `api.py::KeeperHandler._write` currently drops extra claim fields. `store_card_updates.py::_record_spawn_attempt` owns terminal token columns.

## State and ownership

Read the optional JSON object `writer_limits` in the Keeper daemon’s `keeper.json`, through the existing config `_data` view. Its positive integer fields are `max_active_writers` and `hourly_token_budget` (absent means disabled), and `reservation_tokens` (default 200000 input plus output tokens combined, including on roster claims). Load once per daemon configuration revision, inside the claim transaction's policy snapshot. With either bound enabled require writer intent on ordinary single and roster claims. Preserve the existing separately authorized internal worker-lease and spec-claim paths. Keep existing role/project checks, and bind reservations to the authenticated principal. Request intent cannot select an exempt role.

Send a JSON object named `writer_intent` with one string field `reservation_id` in the existing single and batch claim requests. The caller creates one durable opaque ID per launch and keeps the same ID on all retries. Single claims within one feeder roster share it. The Rust installer wraps the existing authenticated `KeeperHandler._write` with the request context so the existing Python body handling, preflight, role checks and request receipts continue to execute. The Rust `spec_gate::commit` wrapper reads the context inside the same Store write transaction. Keep context request-local, even when preflight releases the HTTP lock. Restore it after nested calls and on every exit. In `native_batch_services.rs::request_claim` replace the Python CLI subprocess with a Rust authenticated POST, using the same profile/environment, saved request ID as the reservation ID, and the existing HTTP `Idempotency-Key` header and row/epoch decoding. `lane_claim.rs` allocates and persists a single ID for a launch or supplied roster; `lane_keeper.rs` sends it on each claim and retry.

`feeder/workflow/claims.rs::claim_batch` creates a single ID per roster and threads it through the launch trait and `adapters/launching.rs`, which supplies the JSON body to `keeper_request`. Preserve the existing source order and compensations. `http_error_body` retains the domain reason and count. When limits are enabled require the verified reservation on all presented epochs, including when the caller supplied claims. Keep local-only behavior for runs that carry no Keeper item.

Create Rust-managed `writer_reservations` and `writer_reservation_claims` tables on the existing Keeper database before serving. The reservation primary key is authenticated principal plus reservation ID, with created time, token estimate, and optional linked terminal attempt ID. The member table records canonical item key and granted epoch with a unique (key, epoch) constraint. Reserve the slot and the estimate on the first successful member, in the write transaction. Add each successful member atomically with its epoch. Create the reservation only if at least one row succeeds. For a partial grant, retain it until the caller settles its granted claims. Retries cannot duplicate a slot or reattach a newer epoch. Consult current item lease state for membership and retirement. Keep the existing run ID and terminal attempt producer in `attempt_outcome.rs`. Before the child starts, bind the reservation to that run ID through a Rust-installed authenticated `writer_start` verb with the exact item epochs. Reuse pg-spawnd’s existing launch registration and native batch admission. Settle a refused bind through the existing release path. Verify principal, reservation, current epochs and exact repeat of the binding in the Store write transaction. Match terminal receipts by bound run ID and existing writer role. Refuse any rebind to a different run. Keep one terminal attempt identity per batch. Count terminal `implement`/writer usage once per attempt ID over `(now - 3600s, now]` by end time, plus each outstanding token reservation once. A confirmed release without a start drops the reservation. If a writer may have started and expires or releases without a terminal receipt, retain its estimate for one hour from the last live grant, pending receipt, so expiry cannot immediately refund its budget. Missing input or output metering on a terminal attempt in the window refuses new budgeted claims. Refuse `fleet_cap` before `token_budget`. Carry decimal `used` and `limit` in the existing bounded refusal message, with the same field grammar for single errors and batch rows. Record the approved settings and before/after measurement window in the EXPERIMENT row.

## Call paths

- E1. Keeper single and batch writer JSON → Rust authenticated dispatch wrapper → Rust wrapper around `_commit_claim` in the existing write transaction.
- E2. `rust/plangraph-cli/src/feeder/workflow/claims.rs::claim_batch` surfaces Keeper's refusal and current count.

## Reuse

Reuse Keeper lease epochs, existing run/attempt identities and its retryable-write receipts. Remove the feeder's corresponding limit enforcement when Keeper authority is enabled. Placement limits remain a separate check.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target keeper_merge_refresh::prerequisites::two_writers_cannot_reserve_the_last_fleet_slot. Asserts B1's result. Use two independent Keeper clients and assert one admission, one fleet_cap, one reserved slot, and no duplicate on replay.
- X2. E1, changed. cargo target keeper_merge_refresh::prerequisites::keeper_reserves_and_reconciles_hourly_writer_tokens. Asserts B1's result. Exercise token_budget, window boundary, cancelled or expired grants, partial roster failure and a terminal attempt counted once.
- X3. E2, changed. cargo target feeder_batches::writer_claim_reports_keeper_fleet_limit_without_starting. Asserts B2's result. Stub the Keeper refusal and assert the same code and count reach the decision row. Record the outbound JSON and prove one reservation ID spans the roster.
- X4. E1, changed. cargo target pg-spawnd::native_writer_host::batch_services::tests::native_writer_clients_send_claim_intent. Asserts B1's result. Check native batch replay after an ambiguous reply, ordered results, and the single-lane claim body through its HTTP fixture.

## Non-goals

Changing host placement, extending lease time, and choosing live token spend belong outside implementation.

## Open questions

Choose the initial rollout configuration. Option A, the proposed default, is a six-writer experiment with the owner supplying a finite hourly token ceiling for the rollout. Option B is to retain current limits and defer enforcement until an experiment ceiling and cap are authorized. The implementation can be exercised with synthetic values. Enabling enforcement on live Keeper requires the recorded owner decision.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The claim writer enforces both configured bounds, durably and atomically. | X1 X2 X4 |
| B2 | E2 | The feeder reports the Keeper result and starts no refused writer. | X3 |

The card's check command passes.
