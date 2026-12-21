# R6B-S2-LEGACY-LAUNCH-FAIRNESS

- plan_source. Supplied keeper contract for `plangraph:R6B-S2-LEGACY-LAUNCH-FAIRNESS`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `20c07b20c0f952987d7f4d8d80adb1f6f03ec9f470126c19c1ffb6cd9361c863`.
- tree SHA-256. `61764424c0dc646a0b26146f9802f6ee89abc2fddf02fa61e448c4553a0ab87d`.
- evidence_after_deploy. No deployment in this slice. PLACEMENT-R6B-SPAWND-ADMISSION owns the scoped production canary.

## Objective

Route enabled legacy launches through pg-spawnd admission and preserve fairness across request sizes and roles.

## Decision sources

The item contract requires the full accepted one-door plan note in the implementation brief. The R6B-S1-ADMISSION-HOLDS spec preserves its supervisor and durable discovery requirements and identifies the atomic group boundary. The landed singleton path is in `rust/worker-core/src/run/slot_bind.rs`. Wait for that admission dependency and the resolved questions before dispatch.

## State and ownership

The daemon admits and owns the run for the supervisor lifetime while the bridge is on. A refused or ambiguous grant produces no local launch. Persist request identity and live attempt discovery before accepting a retry. Reuse the existing release behavior for failed grants and exit. Host capacity and any role ceiling come from the approved owner policy. Specify large-request cost and role cap before coding.

## Call paths

The legacy entry is `src/plangraph/spawner/runner.py::Runner.spawn`. Trace `_launch_leg` in `src/plangraph/spawner/seat_spawn.py` and `_continue_writer` in `src/plangraph/spawner/service.py` through that door. Replace the enabled path with the compiled bridge at `src/plangraph/spawner/runner.py:488` and route to the daemon's durable supervisor. The disabled path keeps the original launch behavior. The bridge and the daemon must report the same request and run identity.

## Reuse

Use `rust/worker-core/src/run/supervisor.rs::Supervisor::start` and durable run ownership in `rust/worker-core/src/run/slot_bind.rs`. Reuse the whole-group FIFO semantics in the S1 spec if the resolved large request is a group. `rust/worker-core/src/slots/promote.rs::promote` is a shared slot seam to inspect for compatibility, and a second promotion queue would split ownership.

Resolve each named docs-map placeholder to its exact fragment path when binding the implementation card. Use the trimmed source pattern as specified by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path` and update the card and tree together.

- `docs-map.d/<fragment-for-legacy-launch-admission-test>.map` maps `rust/pg-spawnd/tests/legacy_launch_admission.rs` to `docs/spawner-operations.md`.

## Tests

The legacy runner calls its local process factory at the base. E1 fails without the daemon gate. B1 and X1 pin the selected shared fairness behavior, and E2 protects the baseline off-mode behavior.

- E1 · `legacy_launch_requires_daemon_grant` · `rust/pg-spawnd/tests/legacy_launch_admission.rs` · new. Enter the legacy bridge in enabled mode at the process boundary. Assert zero subprocess launches for refused or unconfirmed admission and exactly one supervised start for the durable grant, including a duplicate request.
- E2 · `legacy_launch_bridge_off_matches_existing_behavior` · `rust/pg-spawnd/tests/legacy_launch_admission.rs` · new. Exercise the same legacy entry with the bridge off. Assert no daemon admission RPC and the original launch and exit contract.
- B1 · `large_legacy_request_survives_small_arrivals` · `rust/worker-core/src/run/supervisor_admission_tests.rs` · changed. Drive the supervisor and fake launcher with a large queued request plus continuing small arrivals. Release slots deterministically and check first grant once the chosen capacity rule permits it.
- X1 · `one_legacy_role_cannot_take_all_host_slots` · `rust/worker-core/src/run/supervisor_admission_tests.rs` · changed. Fill from one role while another queues. Verify the approved role boundary allows the other role to start and that cancellation or retry releases the same capacity exactly once.

## Non-goals

Keep rollout and the live canary in PLACEMENT-R6B-SPAWND-ADMISSION. Leave Python launch code under D-7207 with the single approved compatibility call.

## Acceptance

The card command executes E1, E2, B1 and X1. Record the admitted ordering, role use and launcher counts against a deterministic fixture under both flag values.

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test legacy_launch_admission && cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib legacy_`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Which note and bridge contract is authoritative for the implementation brief? Default. Supply the accepted one-door note and pin the existing bridge switch and call contract. Option. Approve a current Rust cutover brief with the same offline boundary.

- Q2. Which fairness policy should the tests pin? Default. Use the approved group FIFO capacity and configured per-role cap after S1. Option. Use an approved weighted single-request policy with an explicit host role ceiling.
