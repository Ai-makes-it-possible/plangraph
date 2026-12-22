# LEG-STATE-DECLARED-LAUNCH-TARGET-BEFORE-ALIAS

plan_source: sb35-1111 item contract from attended-impl-1111 on pipeline-plan-1110 orders
base commit: 7b6d3fa19
card SHA-256: 7f763ba6b23245fa82a7fa3d57724256845c0ab9f401b6a786e84a62bc52a54d
tree SHA-256: 071a87afcb00378c43a8b7dbac244426c6b1bc40da8cded46ef2997af1ec63f3
evidence_after_deploy: Record a pre-rollout comparison of the native quota and leg-state outputs for inactive declared targets and an alias-only fixture.

## Objective

Resolve the effective launch pool once and use it consistently for provider state and quota admission.

## Decision sources

D-6849 and the supplied review digest prescribe declared effective launch mapping before alias. `src/plangraph/routing_support/opencode_overlay.py::review_child_env` and `src/plangraph/routing_support/opencode_render.py::render_gateway_providers` supply the launch config shape. At this base `src/plangraph/routing_support/leg_state.py::LegAdapter.leg_status` reads a provider from the leg prefix and `src/plangraph/routing_support/quota_snapshots.py::pool_of` maps the known prefixes to pools. Both rules are superseded for legs with a declared launch pool. Reuse the reviewed behavior from the supplied narrow fix as a comparison only if the object is present. The declared modelID of the selected effective provider/model entry and the corresponding approved combo mapping establish the provider.

## State and ownership

Pass one resolved value from the same effective config generation that renders the launch. Distinguish a declared target, an undeclared target eligible for the existing alias fallback, and an unresolved declaration. The primary source is the effective config after request and role resolution, including an explicit single-provider combo such as Spark. In the Q1 default, an empty, malformed or ambiguous declaration yields the new controlled reason `launch_pool_unresolved`. Both readers return unavailable for that reason. Route excludes the leg and launch refuses it before spawning. The base's unknown-pool quota path leaves status unchanged (`src/plangraph/routing_support/quota_snapshots.py:237`), so this case must remain distinct from an absent declaration. Preserve unrelated catalog identity, host reachability, local liveness, stale-row, and agy per-model behavior. No persistent state, leases or credential reads are needed for the resolver.

## Call paths

The selected leg's effective launch mapping feeds both native provider-state and production quota admission. Route and launch each use the same resolver against the configuration they actually use. On launch verify after effective request/render selection and before any process start, with the same account and combo scope that route uses. Route-preview, explicit leg, implement and review launch follow that path. Replace the old alias-only guard on the native launch door as well as the gate lookup; the frozen equivalent is `src/plangraph/spawner/launch_spec.py:246`. A stale or inactive target cannot inherit an active alias provider.

## Reuse

Use the effective config and combo data already consumed by the native planner and launcher. The Placement R11 routing port supplies `route_planner.rs`, a predecessor path absent on this base. Implement one crate-visible resolver and call it from native provider state and quota admission. The snapshot gate is supplied by `docs/specs/SNAPSHOT-RECOVERY-BY-REVISION.md`. Land the snapshot slice first or reconcile shared files across both cards before dispatch. Prefer exposing an existing native resolver from the port if one already supplies this contract, updating the scope before dispatch. Document the route change in the routing and native-port docs named in the card. Use `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path` to resolve canonical mappings. When mapping the recorded-health fixture, remove its existing entry from `docs-map.d/unmapped.json:488` in the same change.

## Tests

Each case is a new Rust test in changed file `rust/pg-spawnd/tests/recorded_route_health.rs`. Build the effective rendered-target and quota fixtures in Rust and drive the native production readers. Leave the embedded Python program at `rust/pg-spawnd/tests/recorded_route_health.rs:54` untouched under D-7207. Assert leg-state and the production gate independently so an earlier health refusal cannot mask an alias-only gate.

- E1, changed file `rust/pg-spawnd/tests/recorded_route_health.rs`, `declared_xai_target_precedes_live_grok_alias` drives provider-state, route and actual implement/review launch admission for a Grok CLI alias with a declared xai launch target. Assert refusal when xai is inactive and when xai is active but exhausted, keeping the alias healthy in both cases.
- E2, changed file `rust/pg-spawnd/tests/recorded_route_health.rs`, `declared_spark_target_uses_meta_pool` drives the same readers with a Spark combo backed by meta-api. Assert the inactive and exhausted meta-api controls and an admitted case with an active, usable meta-api target.
- E3, changed file `rust/pg-spawnd/tests/recorded_route_health.rs`, `alias_only_leg_uses_its_pool` drives provider-state and quota admission for a leg with no declared pool and the existing known alias. Assert it follows that pool. Add a malformed declared row with an otherwise healthy alias and assert `launch_pool_unresolved` from both readers, route exclusion and an explicit launch refusal before the executor is called. If Q1's alternative is approved, keep this negative case for unbound targets and add the admitted case for the approved explicit mapping.

## Non-goals

New routing keys, provider config or combo mapping edits, changes to recovery identity, and Python edits.

## Acceptance

Run E1 through E3 after the native provider-state and snapshot gates are both in the production paths. The current main routes through the Python adapter. Do not dispatch a native helper alone as an implementation of the serving change.

**Question Q1. How should an explicitly declared target with no uniquely resolvable pool be handled?** Default: report `launch_pool_unresolved` and refuse it in both readers. Option: have the router approve an explicit mapping for a specific unresolved target. Keep the refusal for targets still unresolved after applying that mapping. The alias fallback applies only to an absent declaration.

**Question Q2. Which cut owns activation?** Default: schedule this immediately after the native routing cut and native quota-reader wiring, with the snapshot slice reconciled. Option: assign the resolver change to the native cut owner as a separately reviewed part and refresh both cards before the cut.
