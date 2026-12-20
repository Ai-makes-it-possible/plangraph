# LEG-KIMI-K3.1-PRO-REVIEW-SEAT

plan_source: Supplied keeper digest and D-2038. The historical Kimi exclusion remains in force for other Kimi models. Candidate 045bf1588 supplies registration evidence and cites D-7215 for the exact leg.
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 305b65d765ddac5d4078ff5e99ca1c1e50f527d611bc53de7a9f6c3506663e1c
tree SHA-256: 11c77260184a9ab307e20dfb83656d70b6d7a5a275768358de15afdaf12c7891
evidence_after_deploy: Record authenticated model listing and one approved liveness receipt on each eligible OpenCode Go host before claiming served status.

## Objective

Register Kimi K3.1 Pro on OpenCode Go as a review and research candidate under the existing routing policy.

## Decision sources

D-2038 makes `catalog/ai-registry.json` authoritative. The checkout has the older `kimi-k3` model and OpenCode Go provider (`catalog/ai-registry.json:623,3852`), and a pending benchmark row for the Pro ID (`configuration/benchmark_data_pending.json:42`). Add the exact Pro model and native seat with family moonshot, OpenCode harness, Go subscription, review and research roles. Use the conservative 128k advertised window, 100000 usable request tokens and 16384 output cap from the candidate, pending measurement. Treat tool capability as unproven unless witnessed. Listing establishes identity, and runtime discovery establishes serving. Reuse the candidate's explicit registry seat shape. Apply the exact D-7215 admission scope subject to verifying its protected decision when staffing. D-3084 remains in `src/plangraph/planner/route_policy.py::skip_reason`; a family-wide lift would exceed the request.

## State and ownership

The registry owns identity and declared capabilities. Provider discovery and quota own availability. The leg remains subject to context, privacy, same-family, tools, host, quota and benchmark gates. Use the existing Go subscription privacy property and preserve strict missing benchmark behavior. An absent or malformed registry cannot create a candidate.

## Call paths

Load and validate catalog spawner seat rows in a Rust `routing-policy catalog-seats` command. Use the checkout registry and package the same file for installed use. Wire `legs.py` with one native decode call line building the existing leg shape and include loaded seats in the normal pool without a manual order entry. Replace the review allowlist predicate in `routing.py::plan_spawn` with one Rust call line returning dynamic exact eligibility for the registered model and role. Preserve the existing automatic gates and same-family canonicalization on both review and research. Keep the bench gap visible until source-backed data arrives.

## Reuse

Follow the routing-registry skill. Run its standard generated-surface checks and commit any regenerated changes only if this row feeds an existing declared surface. No new gateway combo or manually pinned route is required for the native seat. Match `rust/plangraph-cli/src/routing_policy.rs::run` and the Rust route fixtures.

## Tests

Add `registered_go_pro_is_eligible_for_review_and_research` through the normal route entry point with discovery and quota fixtures. Assert both roles, family exclusion for a Moonshot writer, privacy and width gates, Go limit skip, wrong model/role refusal, and the older Kimi deny. Add `catalog_seats_validate_exact_provider_and_role` through the Rust entry point and exercise checkout and installed resolution, invalid model refs and unproven tools.

## Non-goals

A new gateway combo, changes to fixed review precedence or benchmark measurements inferred from neighboring Kimi models.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test routing_policy && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test benchmark_rows && python tools/registry.py validate
```

The routing-policy dispatcher, catalog and route fixture overlap with the benchmark, provider-order and liveness specs. Assign file ownership before dispatch or sequence these changes on the reviewed integration head.
