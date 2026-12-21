# IMPROVE-PROPAGATION-CHECK

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:IMPROVE-PROPAGATION-CHECK`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `cbf2071d6e1dbacf704e141aee3524c0fe1705586102dad42c9122bd2099e075`
- tree SHA-256. `3d01e3b59b9ad0fc1cd1518b7aa055819a804ad2a3d03d452dde34c1cb670a1c`
- evidence_after_deploy. Publish one real change article and one wave article with replayed source windows, coverage, tolerance bands and excluded-day sensitivity.

## Objective

Judge each verified change on its paired stage metric and assign a system-effect class only at the wave boundary.

## Decision sources

Wave M consists of LAND-BUILD-TO-GREEN-TIMELINE, THROUGHPUT-TELEMETRY, LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS and PIPELINE-BASELINE-S2-ATTEMPT-VIEWS. S2 depends on PIPELINE-BASELINE-S1-GITHUB-INGEST and CI-RED-CLASSIFIER-AUTOFIX. IMPROVE-INVESTIGATION-RECORD must land before this projection. Also require IMPROVE-SURFACE-TABLE and IMPROVE-PROCESS-METRICS. `src/plangraph/views.py::critical_path` describes the plan graph. `rust/plangraph-cli/src/land/timeline.rs::load` and `::critical_path` describe observed landing stages. `rust/plangraph-cli/src/throughput/weekly.rs::run` owns existing measured windows. Use completed stage queue and attempt spend measurements on the same identities and frozen observed windows. Keep the paired or shadow stage result and the wave-level milestone/time and spend judgments distinct.

## State and ownership

The improvement loop owns verified changes and wave membership. Stage comparisons are derived against sealed change ID, comparable pair IDs, the metric and its unit. Recompute and record the measured bottleneck stage after each verified change from the same timeline source, with gaps explicit. The wave record lists included changes, two baseline and two observed metric values, both tolerance bands, included/excluded day sets and coverage. Incomplete observations are inconclusive and carry their reason.

## Call paths

Make the read-only check available to Oversight and feed its verified rows through `rust/plangraph-cli/src/evidence.rs::process` for article publication. Use one frozen oriented comparison for classification. Both metrics inside their bands are non-regression. Improvement outside a band with the other within bounds can qualify as system gain under the frozen table. Record the approved third class and how regressions or opposing results are handled. Recalculate with the recorded excluded days and publish both values and bands beside the result. A change article explicitly defers system effect to its wave.

## Reuse

Reuse stage chronology and critical path calculation from `rust/plangraph-cli/src/land/timeline.rs::report`, the weekly measurement outputs, and established article validation in `rust/plangraph-cli/src/evidence/front_matter.rs`.

## Tests

`propagation_inside_both_bands_is_non_regression` drives the wave command. `propagation_recomputes_stage_after_verified_change` uses paired timeline rows with a moved bottleneck and rejects an unmatched stage result. `propagation_wave_replays_excluded_days_and_reports_gaps` checks both values, both bands, missing data and exclusion sensitivity. The base lacks an improvement propagation judgment.

## Non-goals

Keep the stage collector and investigation lifecycle with their owners. A rolling headline from one change does not supply a wave comparison.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test oversight_propagation`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- What names and predicates govern the three classes, especially conflicting changes? Use system gain, non-regression and regression with harm taking precedence, or require a separate mixed-result disposition. Default proposed is the three named classes with harm precedence and inconclusive as an evidence status.
- Which exact milestone/cost series, tolerance bands and exclusion rules are frozen? Approve a policy before the first wave or pre-register wave-specific values before measurement. Default proposed is pre-registration with no outcome-driven exclusions.
