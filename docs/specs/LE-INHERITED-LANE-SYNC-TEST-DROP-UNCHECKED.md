# Compute the shared lane-only test-drop advisory

plan_source: Keeper item `plangraph:LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED`, `lessons/catalogue.jsonl:218`, D-6606, D-6618, D-6623, D-6624 and D-7133. Includes the report and pre-tip ancestry requirements of `plangraph:TRAIN-GATE-REPORT-LANE-TEST-DROPS`.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: bd6add5be8dbced9075af2f93ade5217a67e1e2a6113cbce99f23fef1e2fa3ec
tree SHA-256: 2b2c9b71428a1e2e2af756a582ae1a3f4d005413e1ee42d5ca92c7372458c83e
evidence_after_deploy: Retain the advisory JSON with the exact base, part heads, candidate and dropping commits from a sealed Git replay.

## Objective

Compute one head-bound Rust advisory for tests lost from included lanes.

## Decision sources

Use the frozen base, included part PRs and exact heads, and final train head pinned by `tools/merge_batch_util.py::active_train` and `rust/plangraph-cli/src/land/train.rs::Manifest`. Match identities within path and test name, following a detected rename on the same lineage. Preserve the parent spec's named and filename-only evidence distinction. A test already present at the frozen base belongs to ordinary test protection. An intentionally excluded part is outside the advisory.

## State and ownership

Read immutable Git objects. An included part's reviewed history can contain a lane-only test that disappears before the recorded part tip. Inspect its own ancestry back to its frozen lane boundary, including the parent carrying the test at an inherited sync. Follow the integration first-parent spine after the part joins and inspect both parents at adopted resolutions. Record the last present-to-absent edge in the final loss lineage. A restoration clears the previous loss. An unresolved history or unreadable object gives an unavailable diagnostic. Stable output records the exact candidate and ordered rows with part PR, part head, path, name or file marker and full removal commit. It has no write or authorization state.

## Call paths

Expose the report in `pg_worker_core::test_drop` and through `pg-spawnd test-drop-report --base BASE --head TRAIN --parts FILE`. Each part row binds an included PR and exact full head. Validate the revisions and their Git relationships before inspecting objects. Return structured empty and unavailable outcomes as well as drops. The caller card [TRAIN-GATE-REPORT-LANE-TEST-DROPS](TRAIN-GATE-REPORT-LANE-TEST-DROPS.md) owns both consumers and its Gate-Edit prerequisite.

## Reuse

Move the existing syntax-tree traversal in `rust/pg-spawnd/src/test_inventory.rs::names` to the public worker-core report module. The `test-inventory` CLI at `rust/pg-spawnd/src/cli.rs:324` calls that same implementation. Use the existing `syn` version and required parsing features in `rust/pg-spawnd/Cargo.toml`, with an explicit worker-core dependency and refreshed lockfile. Keep `syn` with `visit` as a spawner dev dependency for `rust/pg-spawnd/src/agent_view_guard_tests.rs:3`. Preserve the original inventory's command and test harness parity. Use `tools/ci_commit_gate.py::_test_names_from_content`, `_names_at`, `_commit_removes_test` and `_merge_removes_test` as read-only parity references for file and test identity semantics.

## Tests

All cases below run in `rust/pg-spawnd/tests/land_test_drop.rs` (changed file).

- New `train_reports_lane_only_tests_dropped_by_sync_or_resolution` drives the advisory binary over an inherited sync with loss before the pinned tip and a train resolution after the pin. Assert the part, test identity, full removal commit and exact head.
- New `train_facts_show_an_empty_report_for_retained_or_restored_tests` covers kept, restored, renamed, excluded and landing-base cases. Stale snapshots and unreadable objects yield unavailable.
- Existing `rust_test_inventory_matches_the_cargo_test_harness` stays active through the shared inventory implementation (`rust/pg-spawnd/tests/land_test_drop.rs:98`). Use the actual built binary. The report contract has `head`, `status`, `drops` and `error`. Each drop has `part_pr`, `part_head`, `path`, `test_name`, `file_evidence` and `removal_commit`.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/pg-spawnd/tests/land_test_drop.rs` | changed | new `train_reports_lane_only_tests_dropped_by_sync_or_resolution`, `train_facts_show_an_empty_report_for_retained_or_restored_tests`<br>retained `rust_test_inventory_matches_the_cargo_test_harness` |

## Non-goals

Gate and GO caller changes belong to the dependent card. The existing mandatory gate and the frozen Python source and fixtures retain their behavior.

## Acceptance

Run the card's report and inventory fixture command. Require a sealed Git replay with the expected JSON for a named loss, an empty result for a restoration and an explicit unavailable result for incomplete evidence. The dependent card owns deployed parity.

Before dispatch, derive each docs-map filename from the exact source path in its tree row and resolve the placeholder in the executable card and matching tree (`CONTRIBUTING.md:517`). The public specs retain the descriptive placeholders. A placeholder is a planning reference and grants no write access.

## Open questions

The consumer card resolves request and snapshot transport. The advisory accepts one typed, immutable request regardless of transport.
