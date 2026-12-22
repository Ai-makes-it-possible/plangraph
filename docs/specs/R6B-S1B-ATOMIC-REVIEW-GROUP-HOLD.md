# R6B-S1B-ATOMIC-REVIEW-GROUP-HOLD

plan_source: Supplied item contract for plangraph:R6B-S1B-ATOMIC-REVIEW-GROUP-HOLD, batch sb11-1102
base commit: 38e38aaee
card SHA-256: cbdbe69955f8fcecff906355649aafd62fe889bfabbd992c7c60bd35b9ad8b70
tree SHA-256: d1955452b572c3220665fb07ac95d4a505e68d3105c10db650be832bc7db5f8e
evidence_after_deploy: No live step. Attach the named test results and the review and CI receipts required by the item.

## Objective

Charge and bind every required review-group slot before any member enters its launcher.

## Decision sources

Use the staged split-review membership and the daemon-owned slot identity already shipped by S1A. Apply the all-member invariant from the existing R6B S1 admission-holds spec to the current split executor. Keep required membership distinct from later spare replacement. Group size counts member slots against both running and waiting limits. Refuse empty, duplicate or oversized groups before writing a hold.

## State and ownership

One supervisor owns a durable group identifier and the immutable set of member run IDs. Under the existing slot-table transaction, make the entire pending group visible together and charge it as a unit. Bind each member using its S1A identity and release the launcher barrier only after every bind is durable. Keep the lock out of process creation and waits. Failure or cancellation before the barrier withdraws the whole pending group and its proven pre-exec reservations, retrying failed saves. After a member's launch marker, preserve that member until the usual group-end proof. On restart, releasing an abandoned group never implies a started or unverifiable member is dead.

## Call paths

E1. Stage required members in `rust/pg-spawnd/src/review_part_executor.rs::run`, replacing its one-part admit/start loop. Reuse `rust/pg-spawnd/src/review_split.rs::admit_group` for leg occupancy, stage the part launch in `rust/pg-spawnd/src/review_part_launch.rs`, and wait for every durable host-slot bind before any `rust/pg-spawnd/src/runs.rs::start_prepared` enters launch. Release all staged leg reservations and durable holds if any stage fails. Use one supervisor permit for membership with per-member launch bookkeeping. A dry run stops before staging durable holds.
E2. Admit singleton and group requests through `rust/worker-core/src/run/supervisor.rs` under one capacity decision, so a concurrent singleton cannot take charged slots.
E3. Run group recovery before listening via `rust/pg-spawnd/src/reconcile_slots.rs`, reusing `rust/worker-core/src/run/slot_bind/restart.rs::release_pre_exec` through its public re-export in `rust/worker-core/src/run/slot_bind.rs:30`. Retain base compatibility for singleton rows that lack group metadata.

## Reuse

Retain S1A's run claim, durable launch marker, exact-bound identity and recovery proof. Reuse the existing seat reservation at `rust/pg-spawnd/src/seat_admission.rs::reserve_now` for family occupancy. The existing broader admission-holds spec covers the same group invariant. This slice uses the current split executor and committed singleton proof as its base.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/src/review_part_executor_tests.rs`, `review_group_binds_all_required_members_before_launch` drives the binary's real split-review executor with a fake launcher. Record all holds at the first launcher invocation and exercise the admission failure with zero calls.
- **E2**, new test in a changed file, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `group_refusal_releases_every_hold_before_any_launch` drives supervisor with two groups and a competing singleton.
- **E3**, new test in a changed file, `rust/pg-spawnd/src/reconcile_serve_tests.rs`, `startup_reclaims_only_proven_unstarted_group_members` drives daemon restart reconciliation.

## Non-goals

Queue aging belongs to S2A and the compatibility bridge to S2B. An uncertain launch stays held for reconciliation.

Document this cut in `docs/spawner/REVIEW-GROUP-HOLD.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib group_refusal_releases_every_hold && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd group_` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.
