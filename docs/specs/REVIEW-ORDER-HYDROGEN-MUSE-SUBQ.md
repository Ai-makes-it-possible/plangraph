# REVIEW-ORDER-HYDROGEN-MUSE-SUBQ

- plan_source. Operator item Review seats are chosen in the order Gemini Hydrogen high, Muse Ember 1.1, SubQ SHA-256 139fd55161250fae1780e043c5de0b10eb6e271ca54b7a5b6c0fc622d202d4d2
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 96027d130b9c1859b9018ce84d565c8cc14e9ea48a098b1a8b6688248f251bca
- tree SHA-256. 12aed7f08b44b3611e93167079994c9f113314bb72710c7cab0293e7751ad05e
- evidence_after_deploy. After host sync run `plangraph-spawn route --role review` with valid writer-family and card inputs. Record Hydrogen, Muse and SubQ fallback receipts and Kimi eligibility from the quota view. No service deployment is required.

## Objective

Select Hydrogen high, Muse Ember 1.1 and SubQ in catalog order for eligible reviews, with quota-aware Kimi eligibility.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “Review seats are chosen in the order Gemini Hydrogen high, Muse Ember 1.1, SubQ”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Declare ordered review leg IDs as catalog data, validated for uniqueness and agreement with the review inventory. Use the item order within eligible review candidates. The existing required slot and substitution policy at `src/plangraph/planner/legs.py:263` still supplies family coverage. Use structured leg, role, health and quota fields to filter.
- `src/plangraph/planner/legs.py:269` has a three-line literal order used by `src/plangraph/planner/routing.py::plan_spawn`, probes via `routed_review_legs`, and `catalog_seed.py`. Preserve those callers through the Rust catalog projection. Revisit the precedence of the older required-slot policy only if it prevents this item from meeting its acceptance.
- `docs/specs/LEG-KIMI-K3.1-PRO-REVIEW-SEAT.md:15,23` owns the exact `opencode-go-kimi-k3.1-pro` record via `policy.spawner_seats` and the `routing-policy catalog-seats` projection. Its roles are review and research, capabilities are prompt-only with no web or proven repository tools, and `benchmark_optional=true`. Reuse that record and keep the existing filters, including Go quota, writer-family exclusions, privacy and tool-mode gates. Require the registration to land first.
- The item asks for implement eligibility too. `src/plangraph/planner/route_policy.py:122–126` keeps D-3084 in force and the existing Kimi spec authorizes no implement role. Keep implement denied until the operator confirms an exact-leg implement exception and there is evidence for the required implement capabilities. Record that decision and the evidence in the existing catalog record. Preserve D-3084 for other Kimi legs and preserve the current prompt-only review contract.

## State and ownership

- Rust owns load, validation and ordering. Build and validate any compatibility projection from the same catalog revision. A missing or malformed projection must surface a reason and cannot silently restore the old ordering.
- The Rust planner cutover is a blocking dependency for retiring the literal in `src/plangraph/planner/legs.py:269` and replacing its legacy consumers. This item covers the Rust policy and its tests. The prerequisite must identify the retired callers (including probes and seed enumeration) and show that no active path still uses the Python order. Keep Python files read-only in this lane.

## Call paths

- E1. `rust/pg-spawnd/src/placement.rs::route` and `rust/pg-spawnd/src/review_route.rs::select` form the native CLI and API boundary. Apply the catalog authority to the first eligible review and fallback chain, so CLI, initial spawn and retries see the same candidates.
- Coordinate catalog ownership with the capacity item. Land this ordering before the max-leg item. A separate Rust OpenCode review launch cutover owns the launch path from `rust/pg-spawnd/src/launch.rs` and the `src/plangraph/spawner/launch_spec.py::build` lookup. Require an exact catalog-ID launch fixture from that cutover before advertising a newly eligible catalog seat.

## Reuse

- Inspect `81e032048` and `94b9fdb1a` for transferable Rust routing work. A role field from an off-main candidate is insufficient authority to grant implement access. Keep the existing route quota, benchmark, retirement and writer-family filters.

## Tests

- X1. E1, changed. cargo target review_catalog_order::hydrogen_muse_subq_follow_leg_state. Asserts B1's Hydrogen first, Muse when Hydrogen is quota-limited, and SubQ when both earlier legs are unavailable. Test file `rust/pg-spawnd/tests/review_catalog_order.rs` (new).
- X2. E1, changed. cargo target review_catalog_order::kimi_go_roles_respect_quota_and_exact_operator_grant. Asserts B2's exact Go Pro review and research eligibility within the existing capability scope, default implement refusal, enabled implement only with the exact grant and evidence, exclusion of other Kimi legs, and quota exhaustion for every eligible role. Test file `rust/pg-spawnd/tests/review_catalog_order.rs` (new).

## Non-goals

- Do not alter unrelated implementing preferences, add password handling, or apply an OmniRoute deployment for this host-sync change.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies Hydrogen first, Muse when Hydrogen is quota-limited, and SubQ when both earlier legs are unavailable. | X1 |
| B2 | E1 | The exact Kimi Pro seat keeps its registered roles and capability limits. Implement requires the exact-leg grant and evidence. Go quota exhaustion removes it in all authorized roles. | X2 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_catalog_order`

Update `docs/routing.md`, `docs/spawner-leg-state.md` for the affected entry points and committed documentation map.

Before dispatch, expand `docs-map.d/<fragment>.map` in the implementation card and tree to one exact source-keyed row per new Rust file without a matching committed rule. Derive each path with the public `rust/worker-core/src/writer_docs_map.rs::fragment_path` export and map the source to its write-set guide.

## Open questions

- Does the new first seat replace the older required Muse/SubQ pair or order eligible candidates within existing coverage? Default to preserve coverage.
- Should the operator authorize implement for the exact Go Pro ID after capability evidence, or amend the item to retain review and research only? Default to the existing review and research scope. The implement Done criterion remains blocked pending that decision.
