# SUBQ-SAVANT-EVALUATED-KEEP-OR-DROP-AFTER-FREE-PERIOD

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:SUBQ-SAVANT-EVALUATED-KEEP-OR-DROP-AFTER-FREE-PERIOD`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `96eb15df15306ecbff7924afcf859bddf31f3fd9ec8d5b0039fe3d347c0d9375`
- tree SHA-256. `b1b30266a79685cbb79f3d322db0259cacd69c0ca0530b89aa66da19eb2af2b6`
- evidence_after_deploy. Record actual free-access windows and the decision clock, verify registry state against the owner’s recorded decision, and report any expired timing requirement.

## Objective

Record an evidence-backed keep-or-drop decision for SubQ Savant after a five-task comparison against reference legs.

## Decision sources

The December 10 owner order governs evaluation and the paid/drop decision. Main commit 1a067be30 registered the trial leg through D-7190 and `docs/routing.md:344` describes it. `catalog/ai-registry.json`, `src/plangraph/planner/legs.py` and `rust/worker-core/src/review_part_acceptance.rs::REQUIRED_LEGS` show that catalog, planner and required review paths must agree. The direct free date in the supplied contract has passed. The contract gives no verified OpenCode Go end date or completed cohort. Use recorded historical evidence with proven access status and the supplied paid-price counters only with dated authority.

## State and ownership

Freeze task/head/artifact and comparison rubric before any newly authorized draw. Keep raw evidence with the evaluation owner, use synthetic seeded defects only within the approved repository scope, and publish aggregates. Every task/leg row records dispatch and observed served identity, confirmed/false findings, misses, time, timeout, cap hit and input/output evidence for paid-price calculation. Distinguish missing and known zero. Any real paid use or registry cutover requires its existing operator authorization.

## Call paths

Use five matched task kinds from the brief: repository audit with known defects, landed claim-to-evidence check, cross-PR verification of a train, long-transcript handoff recovery, and large-diff review. Compare SubQ Savant against at least two authorized references drawn from Muse Ember, DeepSeek Flash and Claude Sonnet. Review existing trial receipts first. Publish a decision row: keep with allowed roles and authorized paid leg ID, or drop with the D-id and disabled effective route. Verify both ordinary route and required review selection after the separately authorized cutover.

## Reuse

Use `rust/pg-spawnd/src/gateway_witness.rs::record` for observed identity evidence. Follow the routing-registry skill’s confirmed-order and registry validation rules for the cutover. Reconcile retained planner and fallback holders as required by D-7207.

## Tests

`savant_evaluation_requires_five_matched_task_kinds` checks coverage, confirmed misses and duplicate attempt exclusion. `savant_evaluation_cost_and_timeouts_bind_the_served_attempt` checks paid-cost arithmetic and missing evidence. `savant_decision_agrees_with_effective_routes` covers both authorized dispositions and a stale selectable reference. The base records trial registration without this adjudication evidence.

## Non-goals

Keep trial status separate from the paid decision. New evaluation or deployment requires the authorized timing, budget and task access.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test savant_evaluation`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Is there a complete timely historical free cohort or a documented current free OpenCode Go window? Choose historical replay, an explicitly authorized replacement trial with a revised deadline, or close as unevaluable. Default proposed is search authorized archived receipts first and keep the paid decision open without sufficient evidence.
- Which reference pair and keep/drop thresholds apply? Choose two eligible reference legs before seeing outcomes, or include all three if equivalent evidence exists. Default proposed is preserve pre-existing blind assignments where provable and require owner thresholds.
- Who can authorize changes to the retained planner and other route sources for the chosen decision? Use an existing fully effective Rust route owner or schedule an approved port and update the card. Default proposed is keep the cutover blocked until static policies agree with the registry decision.
