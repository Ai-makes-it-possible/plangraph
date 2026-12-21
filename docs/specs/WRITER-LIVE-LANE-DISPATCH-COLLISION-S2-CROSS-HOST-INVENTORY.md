# Make the Keeper writer lane claim atomic across hosts

plan_source: Supplied item `plangraph:WRITER-LIVE-LANE-DISPATCH-COLLISION-S2-CROSS-HOST-INVENTORY`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: c19e0a5c9e6a27af4ec1a8cc76ec540931689aa61dd75b2c2b2be3ab8edfbfa0
tree SHA-256: 02bf7f57d9aebd92429494d813cc78cb13b2fac0b619b736cffd95bc9ce4c234
evidence_after_deploy: After authorized Keeper deployment, record a two-host dry run using one fixture key, the named refusal and claim release or expiry evidence.

## Objective

Prevent two hosts from starting an unapproved writer for the same key by binding launch to a Keeper lease with holder evidence.

## Decision sources

The supplied item names `KEEPER-OPEN-LANES-READ`, `CLAUDE-LANE-ADMISSION` and `LANE-GUARD-SPAWNER-NATIVE-CLI` as prerequisites. `rust/pg-spawnd/src/lane_keeper.rs::admit` reads Keeper lane names, which cannot serialize two simultaneous admissions. `src/plangraph/keeper/store_verbs.py::_commit_claim` and `::heartbeat_batch` show Keeper's task claim epochs and leases. Confirm whether the live contract additionally binds lane and execution host. Use the server clock and typed project key, holder lane, host, run/request ID, expiry and epoch. Check `tools/ci_commit_gate.py::AUTH_DOOR_PATHS` before any server slice.

## State and ownership

Keeper exclusively owns the conditional claim. The writer placement request carries a stable request ID and one holder identity. Admit only after a same-request readback or CAS success for the exact selected host. For multi-key launches reserve atomically where supported, or compensate every acquired epoch on failure before returning. Target registration converts the pre-exec owner to the running lease owner. Renew while a verified writer is live. Release by exact holder and epoch on failure, refusal or terminal settlement. A crash leaves a lease that expires and cannot be released by an older owner after reacquisition. A read-only dry run observes the same availability, while a two-host CAS fixture uses an isolated lease namespace and cleans up.

## Call paths

Route native launch and fleet registration through the shared `rust/pg-spawnd/src/lane_launch.rs` guard at the execution host. Keep the same-host serialization at registration. Build on the typed admission and applied-override receipt flow in `WRITER-LIVE-LANE-DISPATCH-COLLISION`. Rebind this card after that change lands so the lease extends the same ownership flow. Brief preview may perform the read check but cannot acquire a lasting lease. Retry the same verified key/host/request tuple after ambiguous network responses. Recheck remotely issued receipts before exec and bind cancellation and failed launch at `rust/pg-spawnd/src/external_run.rs`.

## Reuse

Reuse `lane_guard::canonical_keys`, current same-host ownership checks, and the epoch/request-key/heartbeat pattern of `rust/pg-spawnd/src/native_batch_services.rs`. If Keeper lacks a compatible CAS API, specify a separately routed Rust server slice for the authoritative endpoint and its Rust transaction/race tests. This card scopes the spawner integration.

## Tests

In the cross-host inventory fixture, drive normal launch with two independent spawner state roots and one Keeper service. Cover `two_hosts_claim_one_key_second_is_refused_with_holder_lane_and_host`, `keeper_unreachable_refuses_without_override`, `claim_released_on_failed_launch` and `claim_lease_expires_after_crash`. Race the two starts at a barrier. Restart one owner. Verify idempotent retry and that stale release cannot remove the other epoch. Preserve existing frozen Keeper tests as evidence, with native CAS tests in the server prerequisite.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/pg-spawnd/tests/lane_admit/cross_host_inventory.rs` | new | new `two_hosts_claim_one_key_second_is_refused_with_holder_lane_and_host`, `keeper_unreachable_refuses_without_override`, `claim_released_on_failed_launch`, `claim_lease_expires_after_crash` |

## Non-goals

No inline Keeper API change or second authority in the spawner. A branch inventory read cannot grant a lease. Unavailability cannot be bypassed by reason text.

## Acceptance

Run the card's `cross_host_inventory` fixture target. Also require the existing or separately landed server CAS check and the two-host dry-run receipt under the deployed contract.

Before dispatch, derive each docs-map filename from the exact source path in its tree row and resolve the placeholder in the executable card and matching tree (`CONTRIBUTING.md:517`). The public specs retain the descriptive placeholders. A placeholder is a planning reference and grants no write access.

## Open questions

- Does Keeper already expose lane, host, holder and expiring CAS in one contract? The options are reuse an existing compatible API, or route a native Keeper prerequisite. The proposed default is route the separate server slice unless the existing API is demonstrated.
- May a distinct holder coexist on operator override? The options are an explicit, audited Keeper override with bounded policy, or require operator reassignment before a new claim. The proposed default is refuse a second CAS holder until routing defines the typed override authority.
