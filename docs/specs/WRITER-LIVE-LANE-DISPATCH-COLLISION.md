# Make live writer lane refusals and applied overrides consistent

plan_source: Supplied item `plangraph:WRITER-LIVE-LANE-DISPATCH-COLLISION`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 63f16fc36be0b39f7645cf40a1023a7a40fca0bf73096aa3db69e216572c1aea
tree SHA-256: 9d3d4dd1f35edd7cd323ad6b4bc2a967b9c7d9a9bcb151fbfb7614ce415bcff1
evidence_after_deploy: No separate deploy beyond the spawner binary. Retain paired admission traces showing the same held lane and applied reason.

## Objective

Enforce the same live-lane refusal and auditable deliberate override before external brief generation and native dispatch.

## Decision sources

Main already has the shared read check from `7bb7a6be7` and applies Keeper overrides to the native card. `rust/pg-spawnd/src/lane_launch.rs::check_writer_lanes` still refuses observed run collisions before it reaches Keeper override logic. `rust/pg-spawnd/src/session/external_run.rs::fresh_prompt_with` saves the supplied reason, while its production adapter discards the guard's applied-reason result. The item calls for shared refusal and applied override evidence. Use canonical item keys, current Keeper lane facts, spawner run status and registered launch ownership.

## State and ownership

The shared read guard owns the collision and applied override decision for the preview. Recheck at actual dispatch. Save the applied normalized reason with the run, item key and held lane after approval. Ignore caller-supplied fields that impersonate admission. An unused reason does not prove an override. Abort before registration on refusal or unavailable evidence in configured mode. Restart carries verified original scope through the current record. The atomic cross-host reservation is owned by the S2 item.

## Call paths

Exercise the typed fleet brief preflight and registration in `session/external_run.rs` and the native target path in `lane_admit.rs::admit_with`. Inspect the secondary `native_batch_admission.rs::check_scope` boundary to ensure a valid applied override and a hard native ownership collision retain their documented handling. If routing authorizes local lane overrides too, include that exact boundary and its tests in a revised card before dispatch.

## Reuse

Keep `lane_launch::check_writer_lanes`, `lane_guard::check_keys` and `lane_keeper::admit` as the shared path. Preserve unique run identity, owner evidence and the separate CAS prerequisite.

## Tests

- `writer_lane_collision_names_holder_in_external_brief_and_native_dispatch` drives both entry points with the same fixture owner and verifies refusal.
- `writer_lane_collision_records_applied_override_in_both_launch_records` asserts verified, normalized reason and rejects blank, forged or unavailable evidence.
- `writer_lane_collision_unused_reason_does_not_appear_as_applied` covers clean admission through both entry points and checks records.
- Cover a local writer collision and a Keeper-only collision separately with the routing-approved override behavior.

## Non-goals

The shared read guard does not implement the S2 reservation service or create a second batch ledger.

## Acceptance

Run the card test. Verify both pathways apply the chosen policy using actual launch record serialization.

## Open questions

- May an override cover a directly observed live writer? The options are retain the landed Keeper-only reason override and keep local active ownership a hard refusal, or authorize a typed deliberate override for that specific holder. The proposed default is Keeper-only. If routing interprets the item as the second option, amend the card to include native duplicate-batch enforcement.
