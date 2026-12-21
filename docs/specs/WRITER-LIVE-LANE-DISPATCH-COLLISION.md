# Make live writer lane refusals and applied overrides consistent

plan_source: Supplied item `plangraph:WRITER-LIVE-LANE-DISPATCH-COLLISION`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: a288047fe193a17d89562c13d60464c867d91fb5981e67cc5735b1ff194c194b
tree SHA-256: f148924e2da4d2291c94f46f69f6e9392622a6b3d51508721c75797fc9650089
evidence_after_deploy: No separate deploy beyond the spawner binary. Retain paired admission traces showing the same held lane and applied reason.

## Objective

Enforce the same live-lane refusal and auditable deliberate override before external brief generation and native dispatch.

## Decision sources

Main already has the shared read check from `7bb7a6be7` and applies Keeper overrides to the native card. `rust/pg-spawnd/src/lane_launch.rs::check_writer_lanes` still refuses observed run collisions before it reaches Keeper override logic. `rust/pg-spawnd/src/session/external_run.rs::fresh_prompt_with` saves the supplied reason, while its production adapter discards the guard's applied-reason result. The item calls for shared refusal and applied override evidence. Use canonical item keys, current Keeper lane facts, spawner run status and registered launch ownership.

## State and ownership

Keep the requested reason in private launch input and use a typed shared result for any applied override. Each receipt binds the normalized reason, the affected item key and held lane from the checked Keeper observation. Persist the final dispatch result with the run after the actual recheck. Clear the applied receipt when the collision disappears. If a different holder appears between preview and dispatch, require a fresh deliberate override. Strip caller-supplied evidence fields before admitting. Abort before registration on refusal or unavailable evidence in configured mode. Recheck a restart using its verified original scope and request. The S2 item owns the separate atomic cross-host reservation.

## Call paths

Return structured holder data from `rust/pg-spawnd/src/lane_keeper.rs::admit` through `lane_launch.rs::check_writer_lanes`. Keep the request and result distinct in `rust/pg-spawnd/src/session/external_run.rs::fresh_prompt_with` and `::recheck_with`. Pass the rechecked result from `session/mod.rs` to registration. Have `lane_admit.rs::admit_with` put the result on the admitted card and `lane_guard.rs::publish_marker` persist that evidence on the native run. Inspect the secondary `native_batch_admission.rs::check_scope` boundary to ensure a valid applied override and a hard native ownership collision retain their documented handling. If routing authorizes local lane overrides too, include that exact boundary and its tests in a revised card before dispatch.

## Reuse

Keep `lane_launch::check_writer_lanes`, `lane_guard::check_keys` and `lane_keeper::admit` as the shared path. Preserve unique run identity, owner evidence and the separate CAS prerequisite.

## Tests

- `writer_lane_collision_names_holder_in_external_brief_and_native_dispatch` drives both entry points with the same fixture owner and verifies refusal.
- `writer_lane_collision_records_applied_override_in_both_launch_records` asserts verified, normalized reason and rejects blank, forged or unavailable evidence.
- `writer_lane_collision_unused_reason_does_not_appear_as_applied` covers clean admission through both entry points and checks records. Update the clean preview and restart fixtures in `session/tests.rs` to assert the optional request stays distinct from actual applied evidence.
- `writer_lane_collision_recheck_records_only_final_authorized_holder` changes the Keeper holder between preview and registration, including a cleared collision. A changed holder cannot reuse the old override.
- Cover a local writer collision and a Keeper-only collision separately with the routing-approved override behavior.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/pg-spawnd/src/session/lane_tests.rs` | changed | new `writer_lane_collision_names_holder_in_external_brief_and_native_dispatch`, `writer_lane_collision_recheck_records_only_final_authorized_holder` |
| `rust/pg-spawnd/src/lane_admit_tests.rs` | changed | new `writer_lane_collision_records_applied_override_in_both_launch_records` |
| `rust/pg-spawnd/src/session/tests.rs` | changed | new `writer_lane_collision_unused_reason_does_not_appear_as_applied` |

## Non-goals

The shared read guard does not implement the S2 reservation service or create a second batch ledger.

## Acceptance

Run the card test. Verify both pathways apply the chosen policy using actual launch record serialization.

## Open questions

- May an override cover a directly observed live writer? The options are retain the landed Keeper-only reason override and keep local active ownership a hard refusal, or authorize a typed deliberate override for that specific holder. The proposed default is Keeper-only. If routing interprets the item as the second option, amend the card to include native duplicate-batch enforcement.
