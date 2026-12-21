# Escalate a train after two distinct red CI rounds

plan_source: Supplied item `plangraph:TRAIN-RED-ESCALATION-AFTER-TWO-ROUNDS`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 21d1fee5407e22c9c415a4deb88b28910491dbce94324e7f3c52104cbe40e99e
tree SHA-256: ff4c2439ca6a0a1523aa4847da3e0f8dacbc0a2d63e6f8237a177d762db08114
evidence_after_deploy: After authorized rollout, query distinct completed CI attempts per landed lineage and compare with the historical four-to-six range for trains 9–11.

## Objective

Escalate a train lineage after two red CI rounds and require fresh exact-tree proof for the replacement that lands.

## Decision sources

The item requires routing's record for D-6679 decision 5, accepted `plangraph:TRAIN-SELECTION-MODEL` and landed `plangraph:LAND-ROLLOUT-SHADOW-CUTOVER`. `AGENTS.md` and `docs/landing-train.md:4` govern current landing. Read completed failed full-suite observations keyed by train lineage, exact head/tree, run and attempt. Attribute using the manifest, failed targets and `rust/plangraph-cli/src/land/failure_attribution.rs::attribute`.

## State and ownership

Extend the existing coordinator journal and pace state. Persist each observed round and transition in one replayable record. A fix head remains in the same lineage until settlement. Re-reading a failed result after restart counts once. The second authorized red round creates exactly one replacement plan. A uniquely attributable part and all transitively blocked descendants are held together. With no unique attribution, split at existing stack boundaries and preserve the held and runnable sets. A refusal or stale plan can't consume another retry or adopt another tree. Release or settle the old candidate through the existing recovery path.

## Call paths

Apply the same count and transition through `rust/plangraph-cli/src/land/tick_recovery.rs::recover` and `rust/plangraph-cli/src/land/driver_recovery.rs::drop_parts`. Keep attribution separate from escalation so unknown attribution can still trigger splitting. Bind replacement publication and CI to the new head/tree through `rust/plangraph-cli/src/land/tick_plan.rs::finish_plan`. Apply the exact tested-tree check at the existing GO/landing verifier before a mutation. A new candidate cannot inherit the old run as its landing proof.

## Reuse

Use `rust/plangraph-cli/src/land/split.rs::Session::red`, `stacks` and `with_descendants`, `rust/plangraph-cli/src/land/train_pace.rs::Pace`, `rust/plangraph-cli/src/land/go_verify.rs::verify`, and the lineage scenarios in `rust/pg-train-model/dynamics.md`.

## Tests

- `red_escalation_two_distinct_rounds_drops_attributed_stack` replays a fix then red and checks transitive descendants and the fresh replacement.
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
