# PLACEMENT-R8-POLICY

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:PLACEMENT-R8-POLICY`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `8f3fd50b6eb9817e0f521664e18906eec42d2544c080e80cd306de5c55a6d089`
- tree SHA-256. `1db5b9d00f89456f0461cfd8d0d4a5ba4abb915499a9a088f9cb8e6644447dbe`
- evidence_after_deploy. Publish daily admitted agent-hours by configured host role, p90 queue wait, lower-tail memory and OOMs during shadow and each role activation, then retain the exact reviewed green change.

## Objective

Evaluate and roll out native host ordering per role while keeping final admission with the receiving host and measuring fleet impact.

## Decision sources

Use the supplied placement rev 6.4 reference (D-3681/D-3685), Rust rule D-3676 and the later operator order on 11-05. The configured delegation server goes first for implement, tool seats, research and tests, the workstation is fallback when it is full or down, and the coding VM retains the D3 role. Obtain canonical aliases from the site profile. `rust/pg-spawnd/src/session/placement.rs::choose` and `::fallback` handle native host choice. `rust/pg-spawnd/src/placement_admission.rs::execute` builds admitting-host telemetry. Existing placement reporting is in `rust/pg-spawnd/src/health_report_placement.rs::report`.

## State and ownership

Write a pure ordered-hosts and reason decision over declared role, effective legs, worktree mode, eligible configured hosts and advisory caller probe. Keep reservation identity and lifecycle in the receiving-host slot state. Candidate ranking allocates nothing. Refusals fall through only where policy allows and the actual attempted host and reason are saved. Keep per-role modes and shadow evidence in the existing placement owner and preserve receiving-side admission on initial, forwarded and retry attempts.

## Call paths

Declare the pure policy once in `rust/pg-spawnd/src/lib.rs` as `pg_spawnd::placement_policy`. The binary's `rust/pg-spawnd/src/placement.rs::route` imports the library policy and is called by the MCP tool `plangraph_agent_route` in `rust/pg-spawnd/src/tools.rs`. The library's `rust/pg-spawnd/src/session/placement.rs::choose` and `::fallback` use the same function. Keep the module portable and role inputs in the existing profile. Feed native review/tool/research/implement and tests through this ranking where policy permits. Use the existing `pg-spawnd health report --json` placement fields and `health sample-placement` producer in `rust/pg-spawnd/src/health_cli.rs::execute` for metrics. Sample both hosting roles daily and preserve denominators and missing data. Compare shadow with applied placement, measure whether the 10–30 minute ticket-aging settings keep p90 queue wait at or below five minutes, and record memory p5 against 3 GB and OOM target zero.

Write each planned docs-map fragment as the single canonical rule shown in its tree row. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Reuse `rust/worker-core/src/slots/policy.rs` ticket aging and `rust/pg-spawnd/tests/placement_shadow.rs` production replay shape. Use `health_report_placement.rs::read_refusals` for existing reasons.

## Tests

`placement_r8_orders_roles_by_owner_policy` covers role, leg and workspace combinations, including delegation-server refusal and workstation fallback. `placement_r8_forwarded_spawn_uses_receiving_admission` rejects a stale optimistic caller probe until the receiver admits. `placement_r8_shadow_records_daily_metrics_without_moving_runs` requires both role sources and checks missing metrics. The base tests headroom and fallback without this complete role rollout contract.

## Non-goals

Keep capacity enforcement on the receiving host and use existing slot ownership. Use logical role aliases in public docs and fixtures.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test placement_r8`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which inline-seat and coding-VM fallback ordering does D3 assign? Use the exact approved external table or leave those role modes shadowed. Default proposed is shadow until the table is available.
- The old workstation 70% target conflicts with reserving it for human use. Transfer the target to delegation-server agent-hours or replace it with a workstation ceiling. Default proposed is show both figures and defer the activation threshold to the owner.
- What window and rollback boundary qualify each role’s shift from shadow to on? Use a fixed owner-approved sample or wait for each role’s reported coverage. Default proposed is require an approved per-role gate.
