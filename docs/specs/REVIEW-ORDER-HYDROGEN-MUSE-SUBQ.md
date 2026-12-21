# REVIEW-ORDER-HYDROGEN-MUSE-SUBQ

- plan_source. Operator item Review seats are chosen in the order Gemini Hydrogen high, Muse Ember 1.1, SubQ SHA-256 139fd55161250fae1780e043c5de0b10eb6e271ca54b7a5b6c0fc622d202d4d2
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 8a4525c7635e4c9d44717a847e7b3e87ab6bb8eb5e6a791867ede45080c247b5
- tree SHA-256. 9479c89fe304f3694ec2fa61e722cc244c51d5a4255a273086a9a23733ebf2ee
- evidence_after_deploy. After host sync run `plangraph-spawn route --role review` with valid writer-family and card inputs. Record Hydrogen, Muse and SubQ fallback receipts and Kimi eligibility from the quota view. No service deployment is required.

## Objective

Select Hydrogen high, Muse Ember 1.1 and SubQ in catalog order for eligible reviews, with quota-aware Kimi eligibility.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “Review seats are chosen in the order Gemini Hydrogen high, Muse Ember 1.1, SubQ”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Declare ordered review leg IDs as catalog data, validated for uniqueness and agreement with the review inventory. Use the item order within eligible review candidates. The existing required slot and substitution policy at `src/plangraph/planner/legs.py:263` still supplies family coverage. Use structured leg, role, health and quota fields to filter.
- `src/plangraph/planner/legs.py:269` has a three-line literal order used by `routing.py::plan_spawn`, probes via `routed_review_legs`, and `catalog_seed.py`. Preserve those callers through the Rust catalog projection. Revisit the precedence of the older required-slot policy only if it prevents this item from meeting its acceptance.
- The pinned catalog has the Kimi model at `catalog/ai-registry.json:668` and the client already includes it in `configuration/opencode/providers.json:12`. Register role eligibility against quota and existing client/host capability. Do not advertise Kimi until the launch resolver recognizes the same catalog leg identity.

## State and ownership

- Rust owns load, validation and ordering. Build and validate any compatibility projection from the same catalog revision. A missing or malformed projection must surface a reason and cannot silently restore the old ordering.
- The three old literal lines may be removed and replaced by one call into Rust only if the driver invokes D-7358 to unblock the merge. Keep the legacy binding name temporarily if needed for callers, as a Rust-fed value. Plan the local query with bounded input/output and no calls back into Python routing. Old Python tests that assert the superseded order are a migration dependency if the valve cannot cover their retirement.

## Call paths

- E1. `rust/pg-spawnd/src/placement.rs::route` and `rust/pg-spawnd/src/review_route.rs::select` form the native CLI and API boundary. Apply the catalog authority to the first eligible review and fallback chain, so CLI, initial spawn and retries see the same candidates.
- Ensure the compatibility entry points still receive eligible IDs for `routed_review_legs` and seed/probe enumeration. Coordinate catalog ownership with the capacity item. Land before the max-leg item or share a reviewed catalog integration.

## Reuse

- Review `81e032048` and `94b9fdb1a` as off-main inputs for catalog compilation and Kimi eligibility. Reuse the Rust portions compatible with this base. Keep the existing route quota, benchmark, retirement and writer-family filters rather than recreating them.

## Tests

- X1. E1, changed. cargo target review_catalog_order::hydrogen_muse_subq_follow_leg_state. Asserts B1's Hydrogen first, Muse when Hydrogen is quota-limited, and SubQ when both earlier legs are unavailable
- X2. E1, changed. cargo target review_catalog_order::kimi_requires_go_quota_for_both_roles. Asserts B2's both review and implement eligibility with quota, and both excluded when that quota ends

## Non-goals

- Do not alter unrelated implementing preferences, add password handling, or apply an OmniRoute deployment for this host-sync change.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies Hydrogen first, Muse when Hydrogen is quota-limited, and SubQ when both earlier legs are unavailable. | X1 |
| B2 | E1 | The fixture verifies both review and implement eligibility with quota, and both excluded when that quota ends. | X2 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_catalog_order`

Update the affected entry-point documentation in `docs/routing.md` as required by the committed documentation map.

Map the new Rust sources and tests to the corresponding guide with the source-keyed fragments in the write set, using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Open questions

- Does the new first seat replace the older required Muse/SubQ pair or only order eligible leg choices within existing coverage? Options are preserve coverage or replace the required pair under an explicit decision. Default to preserve coverage. How is Python retired? Options are the authorized one-line Rust projection under D-7358 or waiting for the existing planner cutover and retiring the obsolete binding there. Default to the Rust work plus the cutover dependency until the driver confirms the valve and legacy test migration.
