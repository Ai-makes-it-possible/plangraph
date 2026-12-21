# R6B-S2A-DAEMON-QUEUE-FAIRNESS

plan_source: Supplied item contract for plangraph:R6B-S2A-DAEMON-QUEUE-FAIRNESS, batch sb11-1102
base commit: 38e38aaee
card SHA-256: c70ed6aa5c56c1d1fad244ee4931ab8250ce602f67ef6ca05522fcb58e922518
tree SHA-256: e6a8e89d70c75b9eb2c89149d3b814cb4fc7c9b40f0756e7bf30868f6fb8efdf
evidence_after_deploy: No live step. Attach the named test results and the review and CI receipts required by the item.

## Objective

Use shared slot aging and role ceilings when promoting daemon requests.

## Decision sources

S1A supplies the durable ticket and S1B supplies group membership. Resolve the validated role from the prepared run. Use the trusted daemon startup policy for per-role ceilings keyed by the existing `rust/worker-core/src/hosts.rs::Role` and for reservations in MB. On a registered host use its configured per-role warmup memory as the default reservation. Require a positive reservation for a daemon role where slot policy is active, with an explicit service override when the registry has no value. Missing required policy refuses admission before the launcher. An omitted override for a role ceiling leaves that role subject to the true host/class caps.

Add optional startup maps through `rust/pg-spawnd/src/serve_options.rs` using `--slot-role-ceilings ROLE=N,...` and `--slot-role-reservations-mb ROLE=N,...`. Use each startup flag once. Keep existing config structs and call sites compatible through constructors or defaults. Validate recognized role keys, positive numbers, and ceilings bounded by the configured host cap. Roles sharing a slot class still have independent ceilings where configured. Use the existing slot classes for accounting and keep the table format. Implement consumes Writer, review consumes Seat, session consumes Session, and research and orchestrate consume Other. Their explicit role ceilings apply independently even when the class is shared. Read each queued ticket's stored role and checked reservation during `rust/worker-core/src/slots/promote.rs::promote` and apply hard class limits from `rust/worker-core/src/slots/policy.rs::decide` alongside the new role ceilings.

## State and ownership

The persisted slot table owns timestamps and charge. The local wait mechanism handles waking, cancellation and handing over the grant. An aged request accumulates headroom as admitted small runs finish. Hard host, disk, worktree and role limits still apply. For a group calculate promotion against all members in one transaction and preserve their immutable request ages. Remove cancelled tickets without resetting the age of other requests. Restart uses the base proof before reusing any held capacity.

## Call paths

E1–E3. Derive role and its demand for each request in `rust/pg-spawnd/src/runs.rs::start_prepared` using the trusted settings injected in `rust/pg-spawnd/src/serve.rs`. In `rust/worker-core/src/run/supervisor.rs` and `rust/worker-core/src/run/slot_bind.rs`, persist the typed role and positive reservation before enqueue and use the same values on bind, wake and restart. Bypass the local FIFO head when shared promotion chooses another admissible request. Apply active and newly held role charges in the same transaction as group admission. The local limit still bounds outstanding workers. The active slot policy never defaults a prepared review or research request to an implement slot with zero demand.

## Reuse

Retain `rust/worker-core/src/slots/promote.rs::take_promotion`, the slot-table lock, existing memory accounting and S1B group release. Feed measured or fixture headroom to the existing policy.

## Tests

- **E1**, changed, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `aged_daemon_request_starts_amid_small_arrivals` drives supervisor wait and promotion with a controlled clock and headroom.
- **E2**, changed, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `daemon_role_ceiling_leaves_room_for_another_role` drives supervisor role ceiling with a waiting singleton and a staged group.

- **E3**, changed, `rust/pg-spawnd/src/serve_tests.rs`, `daemon_role_inputs_reach_the_durable_ticket` drives the configured daemon path with different review and implement roles and positive reservations recorded in queued slots.

## Non-goals

Legacy activation and numerical production tuning are separate. The fixture chooses small positive role caps and memory budgets. Deployments without role-ceiling overrides keep their host and class caps.

Document this cut in `docs/spawner/QUEUE-FAIRNESS.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib daemon_ && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd daemon_role_inputs_reach_the_durable_ticket` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.
