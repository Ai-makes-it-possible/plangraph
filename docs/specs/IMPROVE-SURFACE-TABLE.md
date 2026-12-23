# IMPROVE-SURFACE-TABLE

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:IMPROVE-SURFACE-TABLE`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `c57cb6168c084f422801378dc9ad652715b3ef16272b84ab490372f66f8ca3d4`
- tree SHA-256. `963107b83ded3b95b1e8a9a1c8d6b887584445dc0ecaf093cf1233b7bb01ee97`
- evidence_after_deploy. Generate the first table from the deployed Wave M and investigation inputs. Publish revision, reproducible command, input coverage and unassigned share.

## Objective

Generate a reproducible inventory of improvement cells, including unassigned, with owners, telemetry coverage, investigations and verified yield.

## Decision sources

Wave M consists of LAND-BUILD-TO-GREEN-TIMELINE, THROUGHPUT-TELEMETRY, LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS and PIPELINE-BASELINE-S2-ATTEMPT-VIEWS. S2 depends on PIPELINE-BASELINE-S1-GITHUB-INGEST and CI-RED-CLASSIFIER-AUTOFIX. IMPROVE-INVESTIGATION-RECORD must land before this projection. This is a read-only RT-OVERSIGHT-IMPROVE-LOOP projection in the same stage as IMPROVE-PROCESS-METRICS. `docs/specs/IMPROVE-INVESTIGATION-RECORD.md:15` identifies the owner and `:16` defines `cell` and `policy_version`. `src/plangraph/keeper/schema_pg_baseline.py` has no typed cell registry. `rust/plangraph-cli/src/oversight/mod.rs::command` is the existing Oversight entry point. The historical hand-classified sample is context only. Join by versioned explicit dimensions and canonical item key.

Shared implementation scope. Apply this part after `plangraph:EXPERIMENT-SECOND-REVIEW-FAMILY-MARGINAL-YIELD` within one implementation batch and one owner. These parts edit shared paths (`capabilities.toml`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

Consume an immutable Keeper item census, versioned cell registry and classifier, and the investigation and telemetry projections. Every registered cell appears even when it has no items. Assign every input key exactly once and put ambiguous and uncovered keys into unassigned with typed reasons. Include each cell’s owner, telemetry state, investigation IDs and verified-yield count with unknown outcomes shown. Stable canonical sorting, unique keys, a fixed schema and explicit input revisions make rebuilds byte-identical. Generated output is derived and owns no Keeper state.

## Call paths

Add the read-only surface report to `plangraph oversight`. Accept the pinned input revisions and output a complete deterministic table with classifier version, input key list, row counts and unassigned share. Validate source coverage before computing verified yield. Supply the resulting cell census to the weekly metrics report as a versioned interface.

Write each planned docs-map fragment as the single rule shown in its tree row. The name `docs-map.d/<fragment>.map` uses the lowercase SHA-256 of the trimmed source path. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Consume the investigation owner’s published projection rather than reclassifying its stored outcomes. Use `rust/plangraph-cli/src/oversight/inbox.rs::read_json` for read-only local evidence where applicable and `rust/plangraph-cli/src/land/timeline.rs::load` to deserialize stage rows. The loader does not validate stage names. Use the pinned registry for the approved stage vocabulary, reconciling it with the stage vocabulary documented at `rust/plangraph-cli/src/land/timeline.rs:15`.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `surface_report_rebuild_is_byte_identical` | `rust/plangraph-cli/tests/oversight_surface.rs` | new |
| `surface_report_assigns_each_key_once` | `rust/plangraph-cli/tests/oversight_surface.rs` | new |
| `surface_report_keeps_empty_and_telemetry_missing_cells` | `rust/plangraph-cli/tests/oversight_surface.rs` | new |

`surface_report_rebuild_is_byte_identical` permutes input ordering and repeats the production report. `surface_report_assigns_each_key_once` covers ambiguous classifier outputs and tracks the unassigned share. `surface_report_keeps_empty_and_telemetry_missing_cells` covers empty owner cells and incomplete verification. The base exposes no typed cell report.

## Non-goals

Keep the item graph, assignments, telemetry producers and investigation lifecycle with their existing owners.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test oversight_surface`. Confirm every test ID in the table appears in the corresponding suite’s `-- --list` output and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Who publishes the canonical cell registry and precedence rules? Use the investigation owner’s versioned registry, or require a separately approved versioned mapping as an input. Default proposed is the investigation owner’s registry with unresolved cells displayed as unassigned.
- What evidence distinguishes partial from missing telemetry? Use the denominator publisher’s typed coverage if available, or define a policy with its owners. Default proposed is explicit unknown for unresolved coverage.
