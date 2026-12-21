# Escalate a train after two distinct red CI rounds

plan_source: Supplied item `plangraph:TRAIN-RED-ESCALATION-AFTER-TWO-ROUNDS`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: d2cf1d4a7f2940c494f2dcf03f76af4f12c9268b6345fc573b8705afeb084ea7
tree SHA-256: 34fde8e3d24f51d45265f3be05895a1d32c6cecebcdc46a8830c3727f3e01d5d
evidence_after_deploy: After authorized rollout, query distinct completed CI attempts per landed lineage and compare with the historical four-to-six range for trains 9–11.

## Objective

Escalate a train lineage after two red CI rounds and require fresh exact-tree proof for the replacement that lands.

## Decision sources

The item requires routing's record for D-6679 decision 5, accepted `plangraph:TRAIN-SELECTION-MODEL` and landed `plangraph:LAND-ROLLOUT-SHADOW-CUTOVER`. `AGENTS.md` and `docs/landing-train.md:4` govern current landing. Read completed failed full-suite observations keyed by train lineage, exact head/tree, run and attempt. Attribute using the manifest, failed targets and `rust/plangraph-cli/src/land/failure_attribution.rs::attribute`.

## State and ownership

Extend the existing coordinator journal and pace state. Persist each observed round and transition in one replayable record. A fix head remains in the same lineage until settlement. Re-reading a failed result after restart counts once. The second authorized red round creates exactly one replacement plan. A uniquely attributable part and all transitively blocked descendants are held together. With no unique attribution, split at existing stack boundaries and preserve the held and runnable sets. A refusal or stale plan can't consume another retry or adopt another tree. Release or settle the old candidate through the existing recovery path.

## Call paths

Have `rust/plangraph-cli/src/land/tick_forge.rs::LandingForge::red_recovery` supply an exact failed observation from `tick_recovery.rs::recover`, with attribution optional. In `tick.rs::tick_mode`, pass the observation to the pace journal before choosing a typed outcome: no new red, first round recorded for a fix, or replacement due. Persist a first-round observation and continue scheduling without creating a replacement plan. On escalation, durably bind the replacement plan to its triggering round before any dispatch. If the process stops between journal writes, reconstruct the same pending plan by its lineage and attempt identity. Apply the same transition in `driver.rs::drive_with_verifier` before calling `driver_recovery.rs::drop_parts`. Unknown attribution still triggers stack splitting. Bind replacement publication and CI to the new head/tree through `rust/plangraph-cli/src/land/tick_plan.rs::finish_plan`. Apply the exact tested-tree check at the existing GO/landing verifier before a mutation. A new candidate cannot inherit the old run as its landing proof.

## Reuse

Use `rust/plangraph-cli/src/land/split.rs::Session::red`, `stacks` and `with_descendants`, `rust/plangraph-cli/src/land/train_pace.rs::Pace`, `rust/plangraph-cli/src/land/go_verify.rs::verify`, and the lineage scenarios in `rust/pg-train-model/dynamics.md`.

## Tests

- `red_escalation_two_distinct_rounds_drops_attributed_stack` drives the tick and driver transitions from a first failed attempt through a fix and second red. Assert the first round durably records a fix without a replacement or CI dispatch and the second holds transitive descendants and schedules the fresh replacement.
- `red_escalation_without_attribution_splits_by_stack` preserves inseparable stacks and keeps independently green work eligible.
- `red_escalation_restart_keeps_count_without_double_dispatch` restarts after one red and after durable replacement publication.
- `red_escalation_refuses_landing_on_different_tested_tree` drives GO validation with stale, forged-tree and valid replacement receipts.

## Non-goals

The existing protected queue and CI semantics retain their authority. The spec changes neither rollout authority nor test retry policy.

## Acceptance

Run the card's fixture selection. The live comparison must identify its sample, CI definition, denominator and exact landed lineages.

## Open questions

- To which active landing path does routing bind this legacy rule? The options are retain a replay-only train implementation, or authorize and document a successor coordinator. The proposed default is wait for the recorded decisions and use replay fixtures only.
- Which failed retries constitute a round? The options are a distinct fix and subsequent completed full-CI result, or every distinct completed full-CI attempt on the lineage. The proposed default is count fix rounds, with automatic CI Watch flake reruns under the original round. Have routing confirm against the model before implementing.
