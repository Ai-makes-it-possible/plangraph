# LEG-STATE-DECLARED-LAUNCH-TARGET-BEFORE-ALIAS

plan_source: sb35-1111 item contract from attended-impl-1111 on pipeline-plan-1110 orders
base commit: 7b6d3fa19
card SHA-256: 4cd6659267ff76495e4bf446d7e66e07028044b4d9ff551bafe3c9bfee751b0e
tree SHA-256: 69c81d7af0f008efbfc08fc1bf5396bfee0e4315be5de56ff6942a4052584de0
evidence_after_deploy: Record a pre-rollout comparison of the native quota and leg-state outputs for inactive declared targets and an alias-only fixture.

## Objective

Resolve the effective launch pool once and use it consistently for provider state and quota admission.

## Decision sources

D-6849 and the supplied review digest prescribe declared effective launch mapping before alias. `src/plangraph/routing_support/opencode_overlay.py::review_child_env` and `src/plangraph/routing_support/opencode_render.py::render_gateway_providers` supply the launch config shape. At this base `src/plangraph/routing_support/leg_state.py::LegAdapter.leg_status` reads a provider from the leg prefix and `src/plangraph/routing_support/quota_snapshots.py::pool_of` maps the known prefixes to pools. Both rules are superseded for legs with a declared launch pool. Reuse the reviewed behavior from the supplied narrow fix as a comparison only if the object is present. The declared modelID of the selected effective provider/model entry and the corresponding approved combo mapping establish the provider.

## State and ownership

Pass one resolved value from the same effective config generation that renders the launch. Distinguish a declared target, an undeclared target eligible for the existing alias fallback, and an unresolved declaration. The primary source is the effective config after request and role resolution, including an explicit single-provider combo such as Spark. Preserve unrelated catalog identity, host reachability, local liveness, stale-row, and agy per-model behavior. No persistent state, leases or credential reads are needed for the resolver.

## Call paths

The selected leg's effective launch mapping feeds both native provider-state and production quota admission. Route and launch each use the same resolver against the configuration they actually use. On launch verify after effective request/render selection and before any process start, with the same account and combo scope that route uses. Route-preview, explicit leg, implement and review launch follow that path. Replace the old alias-only guard on the native launch door as well as the gate lookup; the frozen equivalent is `src/plangraph/spawner/launch_spec.py:246`. A stale or inactive target cannot inherit an active alias provider.

## Reuse

Use the existing render and combo authorities described by the Placement R11 routing port spec. Its `route_planner.rs` is a planned predecessor path absent on this base. Implement a single crate-visible resolver in the new module and call it from the native provider-state and quota gate. The proposed native snapshot seam is identified in `docs/specs/SNAPSHOT-RECOVERY-BY-REVISION.md`; order the shared-file work or revise the cards together. Prefer exposing an existing native resolver from the port if one already supplies this contract, updating the scope before dispatch. The protected endpoint logic and unrelated gateway witness transport remain separate. Resolve the canonical mapping using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Tests

Each case is a new test in changed file `rust/pg-spawnd/tests/recorded_route_health.rs`. Extend its recorded provider-health fixtures with a real effective rendered target and quota source. Assert leg-state and the production gate independently so an earlier health refusal cannot mask an alias-only gate.

- E1, changed file `rust/pg-spawnd/tests/recorded_route_health.rs`, `declared_xai_target_precedes_live_grok_alias` drives provider-state, route and actual implement/review launch admission for a Grok CLI alias with a declared xai launch target. Assert refusal when xai is inactive and when xai is active but exhausted, keeping the alias healthy in both cases.
- E2, changed file `rust/pg-spawnd/tests/recorded_route_health.rs`, `declared_spark_target_uses_meta_pool` drives the same readers with a Spark combo backed by meta-api. Assert the inactive and exhausted meta-api controls and an admitted case with an active, usable meta-api target.
- E3, changed file `rust/pg-spawnd/tests/recorded_route_health.rs`, `alias_only_leg_uses_its_pool` drives provider-state and quota admission for a leg with no declared pool and the existing known alias. Assert it follows that pool. Add a malformed declared row and verify the chosen unresolved-declaration policy.

## Non-goals

New routing keys, provider config or combo mapping edits, changes to recovery identity, and Python edits.

## Acceptance

Run E1 through E3 after the native provider-state and snapshot gates are both in the production paths. The current main routes through the Python adapter. Do not dispatch a native helper alone as an implementation of the serving change.

**Question Q1. How should an explicitly declared target with no uniquely resolvable pool be handled?** Default: use the existing unresolved-target admission result and preserve its evidence. Option: have the router define an explicit pool mapping for that target before it becomes eligible. The alias fallback is reserved for an absent declaration in either option.

**Question Q2. Which cut owns activation?** Default: schedule this immediately after the native routing cut and native quota-reader wiring, with the snapshot slice reconciled. Option: assign the resolver change to the native cut owner as a separately reviewed part and refresh both cards before the cut.
