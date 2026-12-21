# Verify the train gate and GO request expose the same lane-only test drops

plan_source: Supplied keeper item `plangraph:TRAIN-GATE-REPORT-LANE-TEST-DROPS`, folded into `plangraph:LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED`.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 4266feff29a6f38fac4bb4dbf1c860a8a338d0217abf2da7fe352ded1b832fea
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Use the same receipt as the canonical spec and verify that the gate and GO request name the same dropping commit for the same train head.

## Objective

Verify that the canonical lane-only test-drop advisory reports losses at both train boundaries without changing the gate exit.

## Decision sources

The implementation contract, including losses already present at a recorded part tip, is [LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED](LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED.md). Main already provides the Rust inventory via `rust/pg-spawnd/src/cli.rs:324` and `rust/pg-spawnd/src/test_inventory.rs::names`.

## State and ownership

Use the canonical report, exact base, candidate and included part heads. The canonical item owns code, fixtures and Gate-Edit activation. This item owns the verification of matching report evidence.

## Call paths

Verify the gate warning and the GO-REQ fact immediately before PLAN through the Rust callers identified in the canonical spec. Follow the existing `tools/merge_batch_util.py::go_key_block` integration boundary when confirming the native replacements. The old Python paths and fixtures are read-only.

## Reuse

Use the existing inventory and the sole canonical advisory and fixtures. Confirm the complete dropped-test identity, part and full removal commit. An unavailable result cannot stand in for an empty report.

## Tests

Use the canonical `train_reports_lane_only_tests_dropped_by_sync_or_resolution` and `train_facts_show_an_empty_report_for_retained_or_restored_tests` fixtures. The canonical report tests are a prerequisite. Use the same report for the activated gate and GO-REQ verification.

## Non-goals

This verification card has no implementation write set. The canonical work includes all caller port and grant dependencies.

## Acceptance

Run the card check after the canonical change lands. Close verification only after comparing the two outputs and their exact head against the exercised fixture or the authorized live train. The report covers a pre-tip inherited sync, integration loss, retained and restored tests, and an unchanged mandatory gate result.
