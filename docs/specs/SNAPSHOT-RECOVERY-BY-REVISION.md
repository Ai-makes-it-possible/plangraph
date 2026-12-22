# SNAPSHOT-RECOVERY-BY-REVISION

plan_source: sb35-1111 item contract from attended-impl-1111 on pipeline-plan-1110 orders
base commit: 7b6d3fa19
card SHA-256: eb331e25e4d7b2038369e33dedb4501786375121e35532deb1d2f0d4cd36a202
tree SHA-256: 43a96f1cd1840ca37a68ce84afc33c2cfee9be20d5eb209a505256b5ec625b90
evidence_after_deploy: Name the release installation in the changelog and retain a read-only quota source and scoped probe readback showing the old and new observation decisions.

## Objective

Let an authorized recovery probe clear only the current exhausted quota observation it proved healthy.

## Decision sources

Use D-6826, D-6873 and D-6880 as supplied. The item declares CODEX-BOOKING-RECOVERY done. The checked-in `docs/specs/CODEX-BOOKING-RECOVERY.md` records a hold and the planned native booking transaction. Reconcile the keeper disposition and verify the production seam before dispatch. This item inherits the booking transaction boundary and keeps independently held Codex bookings intact. The existing Python behavior is the parity reference at `src/plangraph/routing_support/quota_snapshots.py::fetch_snapshot_rows`, `pool_down_until` and `QuotaGate.apply`. The base query chooses the highest ID by provider, connection and window but omits that ID from its result. The route reader uses one quota view per apply and disables caching for local DB reads at `src/plangraph/routing_support/leg_state_flag.py::default_reader`.

## State and ownership

Read the local quota DB in read-only mode. In one snapshot read select one row per provider, connection and window, including durable row ID and the effective reset from that same row. Include the source's verified database identity in a revision binding. Use the selected exhausted observation and exact connection/window scope as proof input. Equal payloads, identical resets, missing observation timestamps and a generic old pass confer no revision match. A replaced or reset source where identity cannot be established cannot supply recovery proof. Keep the current missing or unreadable source behavior and bounded remote cache. An API row without corroborating durable identity cannot be cleared by recovery.

Keep the reservation and settlement transaction under the native booking owner. Read the table's latest per-window rows before choosing a recovery attempt, and close the DB transaction before calling the provider. Immediately before the provider attempt, freeze the exhausted revision for the exact verified probe binding. Record success and any recovery rows together in the existing leg-state store with a unique claim or equivalent idempotency key. A failed, refused, generic, scope-mismatched, late or interrupted result cannot recover an observation. The external snapshot is read-only and can advance before settlement. If it does, old-revision evidence may persist but has no effect on the current decision. A newer row for another account or window stays independent. Missing recovery records on old databases function as no recovery. Preserve the latest active reset among an account's unrecovered exhausted windows. The pool is limited while every observed account is limited and reports the earliest of their reset bounds. Persist no provider credentials.

## Call paths

Implement against the native cut specified by the Placement R11 routing port spec. Its planned `probe_leg.rs` and `probe_state.rs` are predecessor paths, absent at this base. The current probe seam is `src/plangraph/spawner/leg_probe.py::probe` and the transactional reference is `src/plangraph/routing_support/leg_state.py::LegStateStore.record_probe_pass`. Use the same native snapshot reader in the native route and actual implement/review launch admission behind `rust/pg-spawnd/src/placement.rs::route` and `rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch`'s successor. The route and launch owners wire the shared reader as part of this slice after the native doors are available. The scheduled native probe cutover must be active before this item can close. Route and launch each reread the local source at their own decision boundary. Both keep unrelated provider, liveness and booking refusals.

## Reuse

Extend the native quota-reader seam and existing scoped recovery transaction. The new snapshot source path in the card is the proposed home for that seam if the native port has no such module. Update this card to point at the existing module if the port names it differently. Keep CLI and daemon clients on one code path. Reuse the workspace's existing SQLite dependency version from `rust/plangraph-cli/Cargo.toml:21`. No Python edits are planned under D-7207. Keep scheduled reprobe eligibility under the existing scheduled-probe spec. Use current provider resolution for parity in this slice. Land it before `docs/specs/LEG-STATE-DECLARED-LAUNCH-TARGET-BEFORE-ALIAS.md`, which supersedes that lookup in both readers with the shared declared-target rule. Reconcile both cards if the operator chooses a combined cut. Use `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path` to resolve the placeholder before admission.

## Tests

Each case is a new test in the changed `rust/pg-spawnd/tests/codex_quota.rs` Rust fixture. Use a local read-only quota DB seeded by a separate fixture writer, the real production readers and a controlled probe. Port the relevant behavior from the frozen Python fixture without changing it.

- E1, changed file `rust/pg-spawnd/tests/codex_quota.rs`, `test_historical_pass_cannot_clear_later_undated_exhaustion` drives route with a prior generic pass and a current exhausted revision whose observation time is absent. Assert the gate limits and records the snapshot reset.
- E2, changed file `rust/pg-spawnd/tests/codex_quota.rs`, `test_verified_undated_revision_recovers_across_gate_instances` drives the prior transaction seam with a verified pass on that revision, then restarts the reader. Assert matching recovery survives restart, mismatched or unverified accounts and windows stay limited, and a replay cannot settle twice.
- E3, changed file `rust/pg-spawnd/tests/codex_quota.rs`, `test_new_snapshot_arriving_during_probe_remains_limited` inserts a new row with the same payload and a distinct revision after capture but before successful settlement. Assert a fresh decision limits the current row, including across gate restart.
- E4, changed file `rust/pg-spawnd/tests/codex_quota.rs`, `route_and_launch_follow_verified_snapshot_revision` extends the route and actual implement and review launch-spec coverage of `route_and_launch_read_new_codex_snapshot_before_cached_healthy_state_expires` in that file. Before proof assert all three doors refuse. After proof assert all three admit. Append a new undated exhausted revision and assert all refuse again, including when it arrives between a successful route and launch.

## Non-goals

Gateway transport, provider mapping, quota-history reports, and the scheduling cadence. A clock-only pass, a local row age heuristic, and a missing timestamp do not constitute a revision-bound proof.

## Acceptance

Run E1 through E4 and preserve the existing fail-fast regressions. Attach the deployed read-only source revision and the scoped recovery/readback proof after the native wiring is live. Record the deploy step per rule 9.23.

**Question Q1. Which native cut is the implementation prerequisite?** Default: wait for the native route, launch and probe seams and the operator's readback of CODEX-BOOKING-RECOVERY. Option: replan a single native prerequisite tranche covering those seams and this slice, then revise the file set before dispatch.

**Question Q2. What identifies the deployed quota database across replacement?** Default: use an existing durable source generation with the row ID and exact tuple, and withhold recovery where it cannot be verified. Option: have the source owner expose a durable generation before activating recovery. Confirm the live DB's identity contract and undated-row reset input.
