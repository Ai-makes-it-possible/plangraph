# ROUTE-REPLAY-EVAL

plan_source: Supplied item contract for plangraph:ROUTE-REPLAY-EVAL, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 1113b64ad9b9c16abf8b63285f3e00e4a44bb46614717573ddbd4d72d751e8dc
tree SHA-256: 57ef97b4fcaab91d6250a5f2672abe614dea23dfa7a5bd942a7adf15962300c0
evidence_after_deploy: Attach input manifests, matched and excluded counts, the replay output and one recorded router disposition per class.

## Objective

Compute paired route replay metrics and record one routing disposition per task class.

## Decision sources

D-5174, D-6580 and D-6601 require a replay on paired deck outcomes. ROUTE-EFFORT-SWEEP supplies the deck. In each class include only cards with at least two distinct observed arms on the same card version. Bind arm identity to model, effort and harness. Use verified first-attempt outcome and observed spend. Score the exact fixed choices actual, static_v0 and strongest from input bindings. Best-Single chooses one observed arm for the class, and Oracle chooses the best observed arm per card. Break ties using lower observed cost, then stable arm identity.

Q1. How should sparse coverage for a fixed arm be handled? Choose between use one shared matched cohort and report separately which cards were excluded, or let each policy report its own cohort. The proposed default is a shared cohort for comparisons, with per-policy missing counts so a coverage change is visible.
Q2. Which baseline applies to CostSave, and which gap decides the ruling? Choose between cost saved against static_v0 or Best-Single, and Oracle minus actual or Oracle minus Best-Single. The proposed default is that CostSave is against Best-Single and Gap@Oracle equals Oracle minus actual. Confirm against the plan reference before accepting results.

## State and ownership

Treat input snapshots as immutable, validate duplicate card/arm/attempt identities, and keep live rows separate as calibration unless linked to an exact deck card. Cost per verified success includes observed failed-attempt cost. Report undefined for zero verified successes or incomplete cost instead of zero. Derive Gain@Best in percentage points as actual minus Best-Single. Report CostSave as a relative cost difference where the baseline denominator exists. For fewer than 20 matched cards emit insufficient first. Otherwise build above ten points of approved gap, stop at or below ten. Have the attended router write one D-row per class, keyed by class and this evaluation receipt. The command prints a proposed decision and does not send a write.

## Call paths

E1/E2. Register route-replay next to route-shadow in `rust/plangraph-cli/src/main.rs`. Reuse `rust/plangraph-cli/src/route_shadow/input.rs::raw_attempts` for live inputs in that module and share validation and reporting conventions. Parse the paired deck using the resolved ROUTE-EFFORT-SWEEP contract. Print cohort, exclusions, sample count, both measures per policy and the three deltas in readable and machine-readable output.

## Reuse

Retain the route-shadow live metrics and existing structured router ruling conventions in `rust/plangraph-cli/src/router_ruling.rs`. Hold the static policy when sample size is insufficient and record a reread date.

## Tests

- **E1**, new test in a changed file, `rust/plangraph-cli/tests/route_shadow.rs`, `paired_twenty_card_replay_matches_hand_calculation` drives installed plangraph route-replay on paired outcomes and live rows.
- **E2**, new test in a changed file, `rust/plangraph-cli/tests/route_shadow.rs`, `replay_handles_sparse_cells_and_threshold_edges` drives 19-card, exact ten point, and missing cost fixtures.

## Non-goals

This is an offline comparison and a recorded decision. It does not activate rank changes or take a write credential.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test route_shadow` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Resolve each docs-map placeholder before writer scope is installed. Derive the canonical filename from the corresponding source pattern using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. New patterns cover `rust/plangraph-cli/src/route_shadow/replay.rs`. Map to the affected documentation already listed in the write set.
