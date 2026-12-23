# SUBQ-SAVANT-EVALUATED-KEEP-OR-DROP-AFTER-FREE-PERIOD

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:SUBQ-SAVANT-EVALUATED-KEEP-OR-DROP-AFTER-FREE-PERIOD`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `374ad06bc756c1da4879f2786ef11f544360105c83ce79dfc9dd4d423fb8a10c`
- tree SHA-256. `b6d61526dc30fb483ad1f203703714c96d0de74a1e5e9e5211da0453fa4d3f01`
- evidence_after_deploy. Record actual free-access windows and the decision clock, verify registry state against the owner’s recorded decision, and report any expired timing requirement.

## Objective

Record an evidence-backed keep-or-drop decision for SubQ Savant after a five-task comparison against reference legs.

## Decision sources

The December 10 owner order governs evaluation and the paid/drop decision. Main commit 1a067be30 registered the trial through D-7190, and `docs/routing.md:344` describes it. `src/plangraph/planner/legs.py:238`, `src/plangraph/catalog_data.py` and `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS` name effective route holders. `catalog/review-leg-limits.json:7` is the checked-in review limit for the existing leg, read through `rust/worker-core/src/review_leg_limits.rs::ReviewLegLimits::for_leg`. The free leg has no row in `catalog/ai-registry.json`. Touch that gateway registry only if a separately approved paid keep path requires a new entry. The direct free date in the supplied contract has passed. The contract supplies no verified OpenCode Go end date or complete cohort. Identify eligible historical receipts by attested access mode.

Shared implementation scope. Apply this part after `plangraph:IMPROVE-PROPAGATION-CHECK`, `plangraph:PG-LEG-STATS-ROUTE`, `plangraph:RULES-LOOSENED-PORTED-MEANS-PYTHON-DELETED` within one implementation batch and one owner. These parts edit shared paths (`docs/SPAWNER.md`, `docs/operations/windows-popup-diagnostics.md`, `docs/routing.md`, `rust/plangraph-cli/src/evidence.rs`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

Freeze task/head/artifact and comparison rubric before any newly authorized draw. Keep raw evidence with the evaluation owner, use synthetic seeded defects only within the approved repository scope, and publish aggregates. Every task/leg row records dispatch and observed served identity, confirmed/false findings, misses, time, timeout, cap hit and input/output evidence for paid-price calculation. Distinguish missing and known zero. Any real paid use or registry cutover requires its existing operator authorization.

## Call paths

Use five matched task kinds from the brief: repository audit with known defects, landed claim-to-evidence check, cross-PR verification of a set of related pull requests, long-transcript handoff recovery, and large-diff review. Compare SubQ Savant against at least two authorized references drawn from Muse Ember, DeepSeek Flash and Claude Sonnet. Review existing trial receipts first. Publish a decision row: keep with allowed roles and authorized paid leg ID, or drop with the D-id and disabled effective route. Verify both ordinary route and required review selection after the separately authorized cutover.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Read persisted `served_model`, `served_family`, `witness_kind` and mismatch disposition from the dispatched run and exact attempt. `rust/pg-spawnd/src/gateway_witness.rs:278-293` is the producer and `rust/pg-spawnd/src/attempt_outcome.rs:185` records attempt usage fields. The CLI validator checks their exported receipt and does not link the spawner binary. Reuse routing-registry validation for an authorized cutover. Reconcile retained planner and fallback holders under D-7207 before enabling the new decision.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `savant_evaluation_requires_five_matched_task_kinds` | `rust/plangraph-cli/tests/savant_evaluation.rs` | new |
| `savant_evaluation_cost_and_timeouts_bind_the_served_attempt` | `rust/plangraph-cli/tests/savant_evaluation.rs` | new |
| `savant_decision_agrees_with_effective_routes` | `rust/plangraph-cli/tests/savant_evaluation.rs` | new |
| `round3_review_leg_limits_only_tighten_catalog_values` | `rust/worker-core/src/review_leg_limits.rs` | changed |

`savant_evaluation_requires_five_matched_task_kinds` checks coverage, confirmed misses and duplicate attempt exclusion. `savant_evaluation_cost_and_timeouts_bind_the_served_attempt` checks paid-cost arithmetic and missing evidence. `savant_decision_agrees_with_effective_routes` covers both authorized dispositions and a stale selectable reference. `round3_review_leg_limits_only_tighten_catalog_values` preserves the active limit contract or verifies that the retired key no longer resolves. The base records trial registration without this adjudication evidence.

## Non-goals

Keep trial status separate from the paid decision. New evaluation or deployment requires the authorized timing, budget and task access.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib review_leg_limits && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test savant_evaluation`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Is there a complete timely historical free cohort or a documented current free OpenCode Go window? Choose historical replay, an explicitly authorized replacement trial with a revised deadline, or close as unevaluable. Default proposed is search authorized archived receipts first and keep the paid decision open without sufficient evidence.
- Which reference pair and keep/drop thresholds apply? Choose two eligible reference legs before seeing outcomes, or include all three if equivalent evidence exists. Default proposed is preserve pre-existing blind assignments where provable and require owner thresholds.
- Who can authorize changes to the retained planner and other route sources for the chosen decision? Use an existing fully effective Rust route owner or schedule an approved port and update the card. Default proposed is keep the cutover blocked until static policies agree with the registry decision.
