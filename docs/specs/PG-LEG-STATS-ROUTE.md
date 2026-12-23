# PG-LEG-STATS-ROUTE

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:PG-LEG-STATS-ROUTE`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `04ab783acff8dae92e683cbda4d8c0c75dec4d3feb80b01d47845503dfe90eed`
- tree SHA-256. `cf42a737dcf7c6120388db512923648c51fba3f4671e2b4de1cd4ff3d2ad88f3`
- evidence_after_deploy. Record the ROUTE-REPLAY-EVAL decision row or cancellation evidence. For an authorized build, replay mixed decision classes and record shadow routing and proposals before enforcement.

## Objective

Use witnessed class-specific model performance for authorized demotions and weekly promotion proposals while preserving operator writer order.

## Decision sources

The final done clause gates all measured behavior on ROUTE-REPLAY-EVAL. Cancel with its exact D-row if no class has `build`. Only build classes opt in, while stop and insufficient classes keep static policy. `src/plangraph/planner/routing.py::route_card` and `::plan_spawn` own current static route calculation. `rust/plangraph-cli/src/routing_policy.rs::run` exposes the CLI selection bridge. `rust/pg-spawnd/src/gateway_witness.rs::record` provides witnessed served identity. Store evaluated success by served model and class and attach policy and catalog revision provenance. The final clause uses prior weight 16 with class-pooled prior, half-life 60 days, Wilson-80 and floors 0.60/0.75/0.85, superseding conflicting earlier numbers for the build path.

Shared implementation scope. Apply this part after `plangraph:IMPROVE-PROPAGATION-CHECK` within one implementation batch and one owner. These parts edit shared paths (`docs/host-tools.md`, `rust/plangraph-cli/src/oversight/mod.rs`). Record this predecessor if the parts are dispatched separately.

## State and ownership

Read the signed-off replay disposition, pinned policy, catalog and append-only attempt evidence. Use only terminal and attributable observations, deduplicate by attempt, keep unknown serving identity outside measured denominators, and bind decision rows to the input versions and observation cutoff. Keep an expiry/reset receipt for an approved demotion and deduplicate weekly Inbox promotion proposals. A proposal becomes policy only through router approval.

## Call paths

Pass static candidate order from the route owner into a shared native measured policy, filtering only authorized assessments without swapping the operator writer order. Below the approved sample threshold preserve the static behavior until the owner resolves the conflicting clause. For eligible decisions compare expected cost to terminal success and success probability for the supported cheap-then-fallback plan versus direct. Apply cascades only when they strictly reduce expected cost with no loss in success, with ties direct. Apply the authorized L3/L4 strongest-start policy without reordering the writer list. For non-CLI/API paths, prove the same native decision and reconcile the active legacy call tree before rollout.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Use the existing static selection and the persisted gateway attempt witness. Add a crate-visible weekly-promotion publisher to `rust/plangraph-cli/src/oversight/mod.rs` at the same boundary as `rust/plangraph-cli/src/oversight/mod.rs::record_ci_timing`. Its implementation owns the private Inbox transaction and deduplicates by UTC week, served model and class. The route module passes an advisory proposal to this publisher. Preserve static liveness fallthrough separately from measured quality.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `leg_stats_requires_build_class_and_verified_served_model` | `rust/plangraph-cli/tests/leg_stats_route.rs` | new |
| `leg_stats_uses_frozen_decay_bounds_and_stable_order` | `rust/plangraph-cli/tests/leg_stats_route.rs` | new |
| `leg_stats_cascade_requires_cost_gain_without_success_harm` | `rust/plangraph-cli/tests/leg_stats_route.rs` | new |
| `leg_stats_promotions_are_proposals_only` | `rust/plangraph-cli/tests/leg_stats_route.rs` | new |

`leg_stats_requires_build_class_and_verified_served_model` tests mixed replay decisions and ambiguous identities. `leg_stats_uses_frozen_decay_bounds_and_stable_order` covers cutoffs, expired demotion and unchanged relative order. `leg_stats_cascade_requires_cost_gain_without_success_harm` covers cascade, direct, tie and L3/L4. `leg_stats_promotions_are_proposals_only` checks weekly deduplication. Base has no evaluated policy entry.

## Non-goals

Keep OmniRoute provider credentials, hung-leg liveness and operator order under existing owners. No new Python policy logic.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test leg_stats_route`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- What is the exact class-to-floor mapping and does ‘demote-only below n=20’ permit active demotion under 20? Choose the replay owner’s explicit table or wait. Default proposed is static order/eligibility for unresolved and sparse cells, with diagnostics only.
- How should L3/L4 strongest-start coexist with the operator writer order, and which original expiry/promotion thresholds survive? Choose an explicit eligibility policy ratified by the router, or retain static decisions for ambiguous cases. Default proposed is retain static routing pending a reconciled D-row.
- Which native boundary covers all legacy writer, research and seat route callers? Select the owner-approved shared Rust boundary or keep the Rust policy shadow-only. Default proposed is shadow until caller coverage is proved and the card is amended.
