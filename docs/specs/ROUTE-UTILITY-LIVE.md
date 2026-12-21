# ROUTE-UTILITY-LIVE

plan_source: Supplied item contract for plangraph:ROUTE-UTILITY-LIVE, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 664f3fc872cb1a18a251957b45440230277535e4721b8341c7128972deba978e
tree SHA-256: 51980b2917e056386c0c0bd0a7f7afcee3f1690badf26b98894b7eeea9019f9b
evidence_after_deploy: Attach one sanitized shadow receipt per requested role with fixed order, utility order and gaps. Record that the activation flag remains off.

## Objective

Record exact-cell utility rankings beside the current authoritative route for writers and seats.

## Decision sources

D-5696 freezes the live rank pending operator readiness. Use the current serving rank as the observed comparison and D-5696's writer ordering as a versioned regression fixture. Later review family constraints and current native effort rules continue to govern live routes. `src/plangraph/planner/routing.py::plan_spawn` already ranks catalog-measured candidates within tiers but applies policy ordering afterward. The offline `route-shadow` report exists. It does not establish a comparison on every applicable planner call. Use per-effort benchmark rows, role and resolved harness with the approved rank rules and exact generation shared with benchmark evidence.

Q1. Should the historical xhigh winner be asserted only against the D-5696 fixture or replace the live native default? Choose between versioned offline fixture or an operator-approved route amendment. The proposed default is the archived fixture. The live native effort comes from current rules.

## State and ownership

PG_ROUTE_UTILITY defaults off for production rank. Shadow compares the same candidate snapshot with the current route order. For each candidate retain tier, requested and resolved effort, source cell, utility and rank/exclusion reason. A missing row is ineligible in the D-5696 shadow fixture, recorded as a gap, and does not change live admission. Emit one record per originating route decision and reuse its normalized cell on retry. A diagnostic persistence failure cannot reorder the live request.

## Call paths

E1. Compute the utility ranking once in the Rust route planner entry and return the comparison on route JSON through `rust/pg-spawnd/src/placement.rs::route`. For callers that still use `src/plangraph/planner/routing.py::plan_spawn`, use the same Rust request through a single bridge line, with only displaced code deletions under D-7207. Sequence with R11 on the shared Rust planner paths.
E2/E3. Ensure that the existing route-shadow log reader accepts the recorded order and missing-row evidence. Check the retired model-map and unused resolver definitions with a file scan scoped to their old route ownership. Keep used chooser functions.

## Reuse

Use `src/plangraph/routing_support/resolver.py::score_model` and `::rank_candidates` as parity references for the Rust utility function, then use one implementation across the two serving entrances. Reuse the exact-cell evidence contract in the benchmark shadow spec.

## Tests

- **E1**, new, `rust/pg-spawnd/tests/benchmark_rows.rs`, `shadow_utility_uses_exact_effort_harness_and_current_route_order` drives route JSON for implement, review and orchestrate.
- **E2**, new, `rust/plangraph-cli/tests/route_shadow.rs`, `stored_shadow_order_reports_row_removal_and_coverage_diff` drives shadow report over persisted route comparisons.
- **E3**, new, `rust/pg-spawnd/tests/benchmark_rows.rs`, `retired_benchmark_model_mapping_and_unused_resolvers_do_not_return` drives source guard over the retired routing definitions.

## Non-goals

Live activation belongs to ROUTE-UTILITY-FUNCTION-RANKS-IN-PRODUCTION and needs explicit authority. This item does not change missing-row live eligibility.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test benchmark_rows && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test route_shadow` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Rebase after the prerequisite introduces `rust/pg-spawnd/src/route_planner.rs`. Recheck the scope against that landed path before dispatch.
