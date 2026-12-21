# R6B-S2A-DAEMON-QUEUE-FAIRNESS

plan_source: Supplied item contract for plangraph:R6B-S2A-DAEMON-QUEUE-FAIRNESS, batch sb11-1102
base commit: 38e38aaee
card SHA-256: a8833a51144c525594922fd07dd5209040b33e2bc884be9940fe5042cfd850f4
tree SHA-256: 34224f53673a4602dbaa0cdd3e9bd199839a63cb8ba57888e1d4b690c3867bb4
evidence_after_deploy: No live step. Attach the named test results and the review and CI receipts required by the item.

## Objective

Use shared slot aging and role ceilings when promoting daemon requests.

## Decision sources

S1A supplies the durable ticket and S1B supplies group membership. Read the existing host policy, class counts, outstanding reservations, arrival timestamp and bytes requested. Use `rust/worker-core/src/slots/policy.rs::decide` and `rust/worker-core/src/slots/promote.rs::promote` as the shared policy. A fixture sets explicit class ceilings and aging settings.

Q1. If one daemon role has no distinct class in the existing policy, should roles share the class ceiling or receive explicit role keys? The proposed default is to reuse the canonical class mapping and ask for a policy amendment before introducing separate production ceilings.

## State and ownership

The persisted slot table owns timestamps and charge. The local wait mechanism handles waking, cancellation and handing over the grant. An aged request accumulates headroom as admitted small runs finish. Hard host, disk, worktree and role limits still apply. For a group calculate promotion against all members in one transaction and preserve their immutable request ages. Remove cancelled tickets without resetting the age of other requests. Restart uses the base proof before reusing any held capacity.

## Call paths

E1/E2. Change the promotion path under `rust/worker-core/src/run/supervisor.rs` and `rust/worker-core/src/run/slot_bind.rs`. Daemon serving injects the policy via `rust/pg-spawnd/src/serve.rs`. Initial admission and wake-up must see the same policy so a new small request cannot bypass aged demand.

## Reuse

Retain `rust/worker-core/src/slots/promote.rs::take_promotion`, the slot-table lock, existing memory accounting and S1B group release. Feed measured or fixture headroom to the existing policy.

## Tests

- **E1**, new, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `aged_daemon_request_starts_amid_small_arrivals` drives supervisor wait and promotion with a controlled clock and headroom.
- **E2**, new, `rust/worker-core/src/run/supervisor_admission_tests.rs`, `daemon_role_ceiling_leaves_room_for_another_role` drives supervisor role ceiling with a waiting singleton and a staged group.

## Non-goals

Legacy activation and numeric fleet tuning are separate. Preserve the configured policy when no explicit ceiling override is supplied.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib daemon_` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.
