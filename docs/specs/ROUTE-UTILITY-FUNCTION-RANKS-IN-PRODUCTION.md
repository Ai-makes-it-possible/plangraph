# ROUTE-UTILITY-FUNCTION-RANKS-IN-PRODUCTION

plan_source: Supplied item contract for plangraph:ROUTE-UTILITY-FUNCTION-RANKS-IN-PRODUCTION, batch sb11-1102
base commit: 38e38aaee
card SHA-256: bf74d063844fac853cad9a5b3b2370b3e376561fa4d051aae585fbed6b07a466
tree SHA-256: 43e66b7862f2641bd689ab9578e36122dc687531c270ac4702d555cccf2f5500
evidence_after_deploy: After authorized host sync, attach implement, review and research route output for each host's current policy generation. Verify every eligible row carries a scored measurement or prior and that a better eligible measured score ranks first within its band.

## Objective

Rank eligible live-route legs by utility within approved policy constraints.

## Decision sources

D-5696 reserves live-default activation to approved readiness. This card owns the live rank implementation and per-leg scoring evidence. LIVE-FENCE alone enables it on hosts and owns the rollback switch identified by `docs/routing.md:94`. The later benchmark item named at `docs/specs/LEG-BENCHMARKS-FETCHED-PER-EFFORT-AND-UTILITY-SHADOWED.md:41` supplies extra benchmark evidence and the ranking readiness handoff to LIVE-FENCE. It shares this ranking implementation. Record this ownership boundary in the routing reference.

Keep current hard eligibility, canonical family coverage, risk, tool, capability, availability, cost tier and protected route-band rules. Resolve the provider/model/effort/harness tuple after effort overrides. Rank by descending shared Rust u_core within the surviving policy band, then by stable current policy order. A directly measured row with valid cost wins over a prior as the source for the same cell. Use the shared shadow engine's approved score contract and require observed cost for measured rank. The Python default-cost branch in `src/plangraph/routing_support/resolver.py:614` is replaced for this path by the missing-cost behavior at `rust/plangraph-cli/src/route_shadow/input.rs:270`.

Use explicit, approved priors only for low/normal risk and only where the exact cell lacks a usable measurement. Each prior has a cost estimate supported by a cited source, a quality mean and standard deviation, and a validity window. Score at the quality mean minus one standard deviation, clipped at zero, then apply the same shared scorer. Label quoted or derived costs as estimates. Unknown or nonfinite estimates give no score. High/critical routes require directly usable evidence. Require approved inputs before rollout and let the fixture supply its own values.

## State and ownership

The measured catalog and provenance view retain their existing origin list and preference order in `src/plangraph/routing_support/catalog_schema.sql:101`. Store priors separately in an additive, versioned SQLite table owned by the Rust benchmark producer. Key rows by generation, exact provider-qualified model, effort, harness and role. Store mean, deviation, cost estimate, approved source reference and validity bounds. Keep the separate schema in the named SQL file, embedded by the existing Rust catalog writer. Build or validate the table idempotently on existing catalogs and publish complete validated generations transactionally. A missing prior table reads as empty and an invalid generation refuses activation. A scored measured row takes precedence over a matching prior. An invalid measured row remains a measured gap and can use an eligible matching prior only under the approved risk rule.

Use one immutable catalog and policy generation for a route. Report u_core, measured or prior-with-utility, source identity and rank reason for each eligible leg. Coverage gaps block the LIVE-FENCE switch. If a newly active route sees an invalid or incomplete generation, restore the existing serving order for the entire request and emit a named generation or coverage fallback receipt. Retry keeps the original admission evidence.

## Call paths

E1/E2. After R11 and the reviewed utility-shadow contract land, use their shared Rust planner and scorer for preview, normal spawn and review-seat allocation. Read the optional utility-ranking generation from the existing route-policy data at `src/plangraph/planner/route_policy.json`. Absence keeps the fixed live order. LIVE-FENCE sets that field to the admitted generation and clears it on rollback. Keep the selection separate from generation ingestion. The dispatch fixtures exercise both gate states, hard policy bands, same-cell measurement precedence and a whole-route fallback on generation loss.

E3. Extend `rust/plangraph-cli/src/bench_fetch.rs::cli` with `--priors FILE` for a reviewed, versioned prior input. The Rust catalog writer validates and imports a complete generation in one transaction. Keep the measured view unchanged and read priors with a distinct typed query in the Rust planner.

## Reuse

Reuse exact benchmark identity, own-run aggregation, existing rank rules and the benchmark generation contract. Preserve operator safety constraints in `src/plangraph/planner/route_policy.json`. D-5696 and the shadow spec govern behaviour until the authorized switch.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/tests/benchmark_rows.rs`, `live_route_uses_scored_measured_and_prior_candidates` drives implement, review and research route JSON with measured, prior and missing-cost cells. Verify off uses the fixed order, on uses utility, and invalid coverage yields one structured whole-route fallback.
- **E2**, new test in a changed file, `rust/pg-spawnd/tests/review_route_policy.rs`, `utility_preserves_required_review_coverage_and_hard_constraints` drives review route with high-scoring but ineligible candidates.
- **E3**, new test in a changed file, `rust/plangraph-cli/tests/bench_fetch.rs`, `catalog_publishes_provenanced_priors_for_enabled_cells` drives a real SQLite upgrade and two publications. Check same-cell measured precedence, score penalty and provenance, and prove a malformed generation leaves the previous one readable.

## Non-goals

Gateway and registry retuning, additional benchmark publishers and activation on hosts remain with their respective owners. The score uses evidenced costs and explicit estimates from approved inputs.

Document this cut in `docs/spawner/UTILITY-RANKING.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test benchmark_rows --test review_route_policy && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test bench_fetch` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Before dispatch, record R11 and ROUTE-UTILITY-LIVE as Keeper predecessors and require both implementations to be complete. Recover and amend the earlier reviewed shadow triplet on its original lane. Verify that its shared scorer and reviewed evidence are available, then rebase and audit the card against the landed planner. The implementation checks exercise runtime behavior. LIVE-FENCE requires the reviewed evidence receipt before activation.

ROUTE-UTILITY-LIVE owns the retired-source guard, any required one-call D-7207 bridge in `src/plangraph/planner/routing.py::plan_spawn`, and the D-5696 ordering fixture. Its reviewed repair must verify the existing model mapping at `src/plangraph/spawner/bench_entry.py:10`, audit callers before deleting resolver definitions, and prove the fixed xhigh order in an offline fixture. The production cut consumes that Rust score and evidence. It owns neither a second shadow producer nor a second Python bridge. The fixture verifies the fixed default and exercises the approved-generation branch explicitly. Host activation follows that separate GO.
