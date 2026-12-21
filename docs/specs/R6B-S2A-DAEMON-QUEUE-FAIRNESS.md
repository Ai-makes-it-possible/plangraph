# R6B-S2A-DAEMON-QUEUE-FAIRNESS

plan_source: Supplied item contract for plangraph:R6B-S2A-DAEMON-QUEUE-FAIRNESS, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 82382074373a8e96033de4c9db278a4523b3a553045f074fd2a1dc81f4120062
tree SHA-256: 5ffcbe13fc5ebb33accddf0c625047135ebe53e2c64f90c45970cae19ab48400
evidence_after_deploy: No live step. Attach the named test results and the review and CI receipts required by the item.

## Objective

Use shared slot aging and role ceilings when promoting daemon requests.

## Decision sources

S1A supplies the durable ticket and S1B supplies group membership. Resolve the validated role from the prepared run. Use the trusted daemon startup policy for per-role ceilings keyed by the existing `rust/worker-core/src/hosts.rs::Role` and for reservations in MB. On a registered host use its configured per-role warmup memory as the default reservation. Require a positive reservation for a daemon role where slot policy is active, with an explicit service override when the registry has no value. Missing required policy refuses admission before the launcher. An omitted override for a role ceiling leaves that role subject to the true host/class caps.

Add optional startup maps through `rust/pg-spawnd/src/serve_options.rs` using `--slot-role-ceilings ROLE=N,...` and `--slot-role-reservations-mb ROLE=N,...`. Use each startup flag once. Keep existing config structs and call sites compatible through constructors or defaults. Validate recognized role keys, positive numbers, and ceilings bounded by the configured host cap. Keep the daemon's existing `SlotClass::Other` across roles, including when an override applies. This preserves the `max_runs` charge and introduces no writer, seat or session class charge for that door. A configured role ceiling adds an independent cap keyed by the validated role. Count admitted and reserved slots of that role from the same shared table while checking the global cap in the same transaction. Existing class accounting for other doors keeps its own rules. The table stores the role, class and positive reservation as distinct fields. `rust/pg-spawnd/src/serve.rs:102`, `rust/worker-core/src/slots/policy.rs:84`. Read each queued ticket's stored role and checked reservation during `rust/worker-core/src/slots/promote.rs::promote` and apply hard class limits from `rust/worker-core/src/slots/policy.rs::decide` alongside the new role ceilings.

## State and ownership

The persisted slot table owns timestamps and charge. The local wait mechanism handles waking, cancellation and handing over the grant. An aged request accumulates headroom as admitted small runs finish. Hard host, disk, worktree and role limits still apply. For a group calculate promotion against all members in one transaction and preserve their immutable request ages. Remove cancelled tickets without resetting the age of other requests. Restart uses the base proof before reusing any held capacity.

## Call paths

E1–E3. Derive role and its demand for each request in `rust/pg-spawnd/src/runs.rs::start_prepared` using the trusted settings injected in `rust/pg-spawnd/src/serve.rs`. In `rust/worker-core/src/run/supervisor.rs` and `rust/worker-core/src/run/slot_bind.rs`, persist the typed role and positive reservation before enqueue and use the same values on bind, wake and restart. Bypass the local FIFO head when shared promotion chooses another admissible request. Apply active and newly held role charges in the same transaction as group admission. The local limit still bounds outstanding workers. The active slot policy records the actual validated role and its positive reservation. The class stays Other, and any dedicated role ceiling is checked in addition to `max_runs`.

## Reuse

Retain `rust/worker-core/src/slots/promote.rs::take_promotion`, the slot-table lock, existing memory accounting and S1B group release. Feed measured or fixture headroom to the existing policy.

## Tests

- **E1**, new test in a changed file, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `aged_daemon_request_starts_amid_small_arrivals` drives supervisor wait and promotion with a controlled clock and headroom.
- **E2**, new test in a changed file, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `daemon_role_ceiling_leaves_room_for_another_role` drives a configured role ceiling with a waiting singleton and a staged group. Assert that a capped role queues, a different role can use the remaining capacity, and both still consume `max_runs`.

- **E3**, new test in a changed file, `rust/pg-spawnd/src/serve_tests.rs`, `daemon_role_inputs_reach_the_durable_ticket` drives the daemon startup and ticket path for review and implement, with distinct roles and positive reservations. Check with an override and with no role-ceiling override. In both cases assert Other class accounting and global cap enforcement, with spare capacity even when the dedicated writer, seat and session class counts are already at their caps.

## Non-goals

Legacy activation and numerical production tuning are separate. The fixture chooses small positive role caps and memory budgets. With or without role-ceiling overrides, daemon tickets keep their existing `max_runs` cap and Other classification. Positive reservations affect memory eligibility where shared slot policy is enabled.

Document this cut in `docs/spawner/QUEUE-FAIRNESS.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib daemon_ && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd daemon_role_inputs_reach_the_durable_ticket` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.
