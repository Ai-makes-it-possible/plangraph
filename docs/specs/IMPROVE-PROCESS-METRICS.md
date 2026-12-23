# IMPROVE-PROCESS-METRICS

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:IMPROVE-PROCESS-METRICS`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `8f918cc3ba5dea4e585e11d1cbf606b7641c541b398038c3971213b5a9485763`
- tree SHA-256. `452b09d665debc68c873993a8d0c5f4608af1b676ac6f92fbdb9908723c5f71f`
- evidence_after_deploy. Check the first completed live UTC week against the input receipts and publish coverage and missing outcomes.

## Objective

Publish one weekly improve-loop row with verified work, token spend, elapsed verification time, cell coverage and retention of older changes.

## Decision sources

Wave M consists of LAND-BUILD-TO-GREEN-TIMELINE, THROUGHPUT-TELEMETRY, LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS and PIPELINE-BASELINE-S2-ATTEMPT-VIEWS. S2 depends on PIPELINE-BASELINE-S1-GITHUB-INGEST and CI-RED-CLASSIFIER-AUTOFIX. IMPROVE-INVESTIGATION-RECORD must land before this projection. Run read-only in the same stage as IMPROVE-SURFACE-TABLE. `docs/specs/IMPROVE-INVESTIGATION-RECORD.md:16` owns the investigation record. `rust/plangraph-cli/src/throughput/weekly.rs::report` and `rust/plangraph-cli/src/throughput/runs.rs` establish existing weekly windows and attempt usage. Use canonical investigation, change, cell and attempt IDs. Report improvements verified, attributable tokens and their ratio, hypothesis-to-verification elapsed time, cells visited and without telemetry, retention for changes strictly older than 30 days, missing outcomes, available gain classes and LE item counts by level.

Shared implementation scope. Apply this part after `plangraph:IMPROVE-SURFACE-TABLE` within one implementation batch and one owner. These parts edit shared paths (`capabilities.toml`, `docs/host-tools.md`, `rust/plangraph-cli/src/oversight/mod.rs`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

The improvement report is a derived, read-only one-row projection keyed by project, completed UTC week, and input policy version. Use all eligible investigations for coverage and deduplicate usage by attempt. Join hypothesis and terminal verification times only when both are proved. At the week end, distinguish retained, reverted, and unknown outcomes among older eligible changes, and publish counts alongside any rate. Keep LE level unknowns visible and supply numerator and denominator for above-object share. Keep recent verified changes outside the retention denominator.

## Call paths

Expose the row via the existing `plangraph oversight` command family. Consume the same versioned cell and attribution inputs as the surface sibling via its published contract when available, with no extra writer or store. Keep wave classifications unavailable until the propagation owner supplies them. Publish JSON for replay or the ordinary report mechanism and use the same read path for historical runs.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Use the UTC-window conventions of `rust/plangraph-cli/src/throughput/weekly.rs::run`. Keep `weekly::report` private. Add a `pub(crate)` function on the `throughput` facade that returns owned typed usage rows keyed by witnessed attempt, with tokens and coverage. Implement the projection over `rust/plangraph-cli/src/throughput/runs.rs::Inputs::load` within `throughput` so the private `Inputs` and raw records stay internal. Reuse its native run and mirrored-receipt exclusion and surface missing attempt identity rather than inferring it from an aggregate. The Oversight report joins those rows to the prerequisite's investigations and the sibling's typed cell data.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `improve_week_counts_missing_retention_outcomes` | `rust/plangraph-cli/tests/oversight_improve_weekly.rs` | new |
| `improve_week_deduplicates_attempts_and_counts_le_levels` | `rust/plangraph-cli/tests/oversight_improve_weekly.rs` | new |
| `improve_week_reports_coverage_with_zero_denominators` | `rust/plangraph-cli/tests/oversight_improve_weekly.rs` | new |

`improve_week_counts_missing_retention_outcomes` drives a fixture with verified changes older than 30 days, unknowns and reverts. `improve_week_deduplicates_attempts_and_counts_le_levels` covers retries, missing usage, above-object share and unknown levels. `improve_week_reports_coverage_with_zero_denominators` covers no-telemetry cells and unavailable elapsed time. The base weekly throughput report lacks these fields.

## Non-goals

Keep item creation, investigations and Wave M collection with their existing owners. The weekly row reports observed outcomes.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test oversight_improve_weekly`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which retention evidence counts as still in use? Choose a trusted repository/deploy linkage or a partly manual attestation with coverage. Default proposed is trusted linkage and unknown where it cannot establish an outcome.
- Which elapsed summaries and LE denominator should be frozen? Choose explicit median and p90 with known pair counts or a single median. Default proposed is median and p90, with all classified LE items forming the denominator and unknown levels reported beside it.
