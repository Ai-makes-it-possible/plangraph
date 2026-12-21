# PLACEMENT-R11-ROUTING-PORT

plan_source: Supplied item contract for plangraph:PLACEMENT-R11-ROUTING-PORT, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 67ff2b2746a3c8864868fe92eab82ec3d0b0dc4f53370bd216b4d1ea3a6e3c7f
tree SHA-256: 248ce691f76dc10106e115ef7d56ae5e11f5bc8f9c5fb41e2d215f20cb3f8f81
evidence_after_deploy: Record the compared function, input generation, covered CLI and daemon entries, and resolved mismatches for every cut. Attach final dependency and deployed import read-back before removing the adapter.

## Objective

Move routing and launch decisions to Rust with staged parity before deleting the Python adapter.

## Decision sources

D-6524, D-6528, D-6530 and D-6598 establish one Rust engine with staged parity; R10 controls final compatibility cutover. Baseline policy is the current serving policy, including later paired review and effort rules. Record any approved policy change separately. Load the existing route policy data and measured catalog inputs, maintaining full provider, model, effort and harness identity. `src/plangraph/planner/routing.py::plan_spawn`, `src/plangraph/spawner/launch_spec.py::build`.

Q1. Which external callers may still import the planner or launch-spec modules? Choose between migrate them in their consuming repository before deletion, or keep thin one-call compatibility shims during their approved sunset. The proposed default is to require caller read-back, then delete the displaced Python implementation. Amend each deletion card with the verified Python imports and test deletions before dispatch.
Q2. Which quota and watchdog boundaries should enter the last adapter-removal cut? Choose between move alongside the port after their dependencies land, or retain those points as separately tracked prerequisites. The proposed default is to sequence them as separate prerequisites. This card does not give quota and watchdog changes deployment approval.

## State and ownership

Slice 1 freezes route inputs and compares typed route/seat decisions and refusal rows. Slice 2 freezes launch-spec inputs and compares command, environment contract and planned side effects before applying them. The actual side is the only publisher and launcher. Run Python shadow in a temporary state, deny live resource writes, suppress or redirect leases, and never launch a real process from shadow. Redact environment values from mismatches. Slice 3 switches callers when comparable fixtures pass, then retires the adapter once its last verb is migrated. Existing result IDs, statuses, booking order and refusal semantics survive a mixed-version interval.

## Call paths

E1/E2. Port the route and launch decisions behind `rust/pg-spawnd/src/placement.rs::route` and the registered leg catalog in `rust/pg-spawnd/src/leg_ref.rs`. Port preview, explicit, routed and split review via their shared inputs. Preserve review family admission, role pins, tier, tools, large-context, risk and availability checks.
E3. Preserve the response and side-effect ordering at `rust/pg-spawnd/src/launch.rs`. Compare state directory create/sweep plans, host admission, command construction and refusal serialization with separate stores.
E4. Verify `rust/pg-spawnd/src/adapter.rs` callers and the CLI and installed unit inputs listed in the card. Audit bootstrap and watchdog consumers. The read set captures direct Python imports of the planner modules. Those readers keep their imported interface until migrated or explicitly retired in their own caller scopes. Any retained Python compatibility module is a thin delegation with displaced implementation deleted. Python writes in the card are displacement only, with at most one line calling Rust at a retained boundary. Move Rust CLI site helpers to the native command as their last Python dependency is replaced. Run the planned deletions only when every direct import and deployed module invocation has an approved transition. For any caller found outside the card, reopen the scope with the owner before deleting the dependency.

## Reuse

Use the existing transport and JSON contracts, catalog schema and route-policy data. The benchmark evidence and utility-shadow item owns the exact catalog generation and evidence contract. Retain S1 and S2 admission as prerequisites to the final launch swap.

## Tests

- **E1**, new, `rust/pg-spawnd/tests/review_route_policy.rs`, `rust_planner_matches_legacy_route_for_review_writer_and_research` drives daemon route with matching fixed inputs and an isolated parity process.
- **E2**, new, `rust/pg-spawnd/tests/benchmark_rows.rs`, `route_port_preserves_benchmark_identity_and_refusal_evidence` drives tuple lookup, role eligibility and distinct failure classes.
- **E3**, new, `rust/pg-spawnd/tests/placement_tools.rs`, `route_and_launch_shadow_leave_live_state_untouched` drives adapter route and launch-spec requests with disposable state.
- **E4**, new, `rust/pg-spawnd/tests/placement_spawn.rs`, `native_route_and_launch_run_without_python_adapter` drives installed CLI and daemon after compatibility migration.

## Non-goals

Keep provider registry, route preference changes and live utility activation outside parity. A slice that still has a Python-only caller retains its compatibility boundary.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_route_policy --test benchmark_rows --test placement_tools --test placement_spawn` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Resolve each docs-map placeholder before writer scope is installed. Derive the canonical filename from the corresponding source pattern using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. New patterns cover `rust/pg-spawnd/src/route_planner.rs`. Map to the affected documentation already listed in the write set.
