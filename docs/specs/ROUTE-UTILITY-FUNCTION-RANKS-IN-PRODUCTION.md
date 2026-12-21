# ROUTE-UTILITY-FUNCTION-RANKS-IN-PRODUCTION

plan_source: Supplied item contract for plangraph:ROUTE-UTILITY-FUNCTION-RANKS-IN-PRODUCTION, batch sb11-1102
base commit: 38e38aaee
card SHA-256: dff215296a326794da217c8c5660d8078efdf44a626f26c3ff713444f5e435c9
tree SHA-256: de012924c57aafbdda70b938fed5c687e4b194cceb5a33691afe7ea7bdfff133
evidence_after_deploy: After authorized host sync, attach implement, review and research route output for each host's current policy generation. Verify every eligible row carries a scored measurement or prior and that a better eligible measured score ranks first within its band.

## Objective

Rank eligible live-route legs by utility within approved policy constraints.

## Decision sources

The supplied production item asks for utility to rank live legs. D-5696 retains the fixed live rank pending readiness; ROUTE-UTILITY-LIVE is its shadow prerequisite. The benchmark-shadow spec also leaves activation to its named later item. Reconcile those two scopes before activation and execute only one production cut. Keep hard role, writer-family, paired-seat, risk, context, tools, cost tier, ground truth and availability constraints. Resolve utility from the actual provider/model/effort/harness tuple after effort overrides. Only proposals for policy-neutral changes belong in this cut.

Q1. Which priors and uncertainty penalty should cover missing or explicitly unmeasured enabled cells? Choose between approved conservative priors per role/tier with versioned uncertainty, or wait for direct measurements. The proposed default is to use conservative approved priors for allowed risk bands only. Record prior identity, provenance and limitations. Do not substitute stale rows forbidden by current rank rules.
Q2. Which approved operator ordering constraints survive activation? Choose between hard constraints from the current policy with score as the priority inside each band, or an explicit operator amendment to selected bands. The proposed default is to preserve hard policy bands and use score plus a stable tie-break within each. Require written readiness approval under D-5696.

## State and ownership

The benchmark producer publishes a versioned generation via the existing catalog with measured outcomes and cost/time evidence, plus typed priors. The route owns its immutable generation at admission. Emit non-null u_core and a measured or prior-with-utility source for every eligible candidate. If coverage for an otherwise eligible candidate is incomplete, use the readiness gate and emit the coverage error before activating. Keep the prior policy during preparation. In a live generation failure return a structured refusal or approved fallback policy per the activation decision, with a receipt. Preserve recorded admission and safe rollback across host sync.

## Call paths

E1/E2. Use the same Rust utility implementation established by ROUTE-UTILITY-LIVE for route preview, ordinary spawn and review-seat allocation. Feed sorted eligible candidates into the existing review allocator without permitting better utility to bypass required family seats. Exercise the final order at the entry after legacy and native policy resolution.
E3. Publish measurements and approved priors via `rust/plangraph-cli/src/bench_fetch.rs::cli` and its catalog module. Apply the production policy through host sync only after coverage and shadow read-back.

## Reuse

Reuse exact benchmark identity, own-run aggregation, existing rank rules and the benchmark generation contract. Preserve operator safety constraints in `src/plangraph/planner/route_policy.json`. D-5696 and the shadow spec govern behaviour until the authorized switch.

## Tests

- **E1**, new, `rust/pg-spawnd/tests/benchmark_rows.rs`, `live_route_uses_scored_measured_and_prior_candidates` drives implement, review and research route JSON with frozen catalog input.
- **E2**, new, `rust/pg-spawnd/tests/review_route_policy.rs`, `utility_preserves_required_review_coverage_and_hard_constraints` drives review route with high-scoring but ineligible candidates.
- **E3**, new, `rust/plangraph-cli/tests/bench_fetch.rs`, `catalog_publishes_provenanced_priors_for_enabled_cells` drives catalog ingestion with measured, sparse and unavailable observations.

## Non-goals

The item does not retune the shared registry, invent cost values for unknown spend, or dispatch a model to fill an evidence gap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test benchmark_rows --test review_route_policy && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test bench_fetch` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Rebase after the prerequisite introduces `rust/pg-spawnd/src/route_planner.rs`. Recheck the scope against that landed path before dispatch.
