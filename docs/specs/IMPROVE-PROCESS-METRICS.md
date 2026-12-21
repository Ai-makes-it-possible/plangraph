# IMPROVE-PROCESS-METRICS

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:IMPROVE-PROCESS-METRICS`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `51a5ebadba02a9b8a0970a0eecaa287ed9f03287845a22f2de7de1968758c4cd`
- tree SHA-256. `48739a07157c7a0788946d8597cf03d0bcfa5178a2de7234217f57564c0b8351`
- evidence_after_deploy. Check the first completed live UTC week against the input receipts and publish coverage and missing outcomes.

## Objective

Publish one weekly improve-loop row with verified work, token spend, elapsed verification time, cell coverage and retention of older changes.

## Decision sources

Wave M consists of LAND-BUILD-TO-GREEN-TIMELINE, THROUGHPUT-TELEMETRY, LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS and PIPELINE-BASELINE-S2-ATTEMPT-VIEWS. S2 depends on PIPELINE-BASELINE-S1-GITHUB-INGEST and CI-RED-CLASSIFIER-AUTOFIX. IMPROVE-INVESTIGATION-RECORD must land before this projection. Run read-only in the same stage as IMPROVE-SURFACE-TABLE. `docs/specs/IMPROVE-INVESTIGATION-RECORD.md:15` owns the investigation record. `rust/plangraph-cli/src/throughput/weekly.rs::report` and `rust/plangraph-cli/src/throughput/runs.rs` establish existing weekly windows and attempt usage. Use canonical investigation, change, cell and attempt IDs. Report improvements verified, attributable tokens and their ratio, hypothesis-to-verification elapsed time, cells visited and without telemetry, retention for changes strictly older than 30 days, missing outcomes, available gain classes and LE item counts by level.

## State and ownership

The improvement report is a derived, read-only one-row projection keyed by project, completed UTC week, and input policy version. Use all eligible investigations for coverage and deduplicate usage by attempt. Join hypothesis and terminal verification times only when both are proved. At the week end, distinguish retained, reverted, and unknown outcomes among older eligible changes, and publish counts alongside any rate. Keep LE level unknowns visible and supply numerator and denominator for above-object share. Keep recent verified changes outside the retention denominator.

## Call paths

Expose the row via the existing `plangraph oversight` command family. Consume the same versioned cell and attribution inputs as the surface sibling via its published contract when available, with no extra writer or store. Keep wave classifications unavailable until the propagation owner supplies them. Publish JSON for replay or the ordinary report mechanism and use the same read path for historical runs.

## Reuse

Use `rust/plangraph-cli/src/throughput/weekly.rs::run` window conventions, throughput usage joins, and the typed investigation and cell sources introduced by the prerequisite and sibling.

## Tests

`improve_week_counts_missing_retention_outcomes` drives a fixture with verified changes older than 30 days, unknowns and reverts. `improve_week_deduplicates_attempts_and_counts_le_levels` covers retries, missing usage, above-object share and unknown levels. `improve_week_reports_coverage_with_zero_denominators` covers no-telemetry cells and unavailable elapsed time. The base weekly throughput report lacks these fields.

## Non-goals

Keep item creation, investigations and Wave M collection with their existing owners. The weekly row reports observed outcomes.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test oversight_improve_weekly`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Which retention evidence counts as still in use? Choose a trusted repository/deploy linkage or a partly manual attestation with coverage. Default proposed is trusted linkage and unknown where it cannot establish an outcome.
- Which elapsed summaries and LE denominator should be frozen? Choose explicit median and p90 with known pair counts or a single median. Default proposed is median and p90, with all classified LE items forming the denominator and unknown levels reported beside it.
