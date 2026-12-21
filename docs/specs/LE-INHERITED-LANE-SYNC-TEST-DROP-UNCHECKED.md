# Report lane-only test drops from the train gate

plan_source: Keeper item `plangraph:LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED`, `lessons/catalogue.jsonl:218`, D-6606, D-6618, D-6623, D-6624 and D-7133. Includes the report and pre-tip ancestry requirements of `plangraph:TRAIN-GATE-REPORT-LANE-TEST-DROPS`.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 1821d95b06cbeae57cef70d266c041bf36a28acb265289a64ff319ecd15c0993
tree SHA-256: d665cc72f6b7a78c0540067fc675492afcb1e572c2728e663f25d10c7c762d2a
evidence_after_deploy: Keep the exact base, included part heads, candidate head, both report outputs and the resolved dropping commits from the next authorized train.

## Objective

Publish the same advisory for lane-only test losses in the commit gate and the train facts used by the PR body and GO request.

## Decision sources

Use the frozen base, included part PRs and exact heads, and final train head pinned by `tools/merge_batch_util.py::active_train` and `rust/plangraph-cli/src/land/train.rs::Manifest`. Match identities within path and test name, following a detected rename on the same lineage. Preserve the parent spec's named and filename-only evidence distinction. A test already present at the frozen base belongs to ordinary test protection. An intentionally excluded part is outside the advisory.

## State and ownership

Read immutable Git objects. An included part's reviewed history can contain a lane-only test that disappears before the recorded part tip. Inspect its own ancestry back to its frozen lane boundary, including the parent carrying the test at an inherited sync. Follow the integration first-parent spine after the part joins and inspect both parents at adopted resolutions. Record the last present-to-absent edge in the final loss lineage. A restoration clears the previous loss. An unresolved history or unreadable object gives an unavailable diagnostic. Stable output records the exact candidate and ordered rows with part PR, part head, path, name or file marker and full removal commit. It has no write or authorization state.

## Call paths

The sole Rust advisory is `pg-spawnd test-drop-report --base BASE --head TRAIN --parts FILE`. Each part row has an included PR and exact full head. Validate the snapshot binding before inspecting objects. Use one structured result, including an explicit empty or unavailable result, for the warning at the commit gate and the `TEST-DROP` fact before PLAN. Preserve GO-KEYS and GO-DEFERRED. The existing shared rendering edge is `tools/merge_batch_util.py::go_key_block`, reached by `tools/merge_batch_land.py::render_body` and `::cmd_go_req`. Those frozen Python callers identify the integration points for the Rust caller ports. The report can be built and exercised directly. Enabling it in either production consumer requires the corresponding Rust caller and a routing Gate-Edit grant for the protected gate path. Once enabled, both consumers use the same report and neither may synthesize a separate advisory. The report never changes the mandatory gate result.

## Reuse

Call the landed `rust/pg-spawnd/src/test_inventory.rs::names` traversal for Rust identities. Keep the existing `test-inventory` CLI at `rust/pg-spawnd/src/cli.rs:324` and its harness parity regression. Use `tools/ci_commit_gate.py::_test_names_from_content`, `_names_at`, `_commit_removes_test` and `_merge_removes_test` as the legacy parity oracle for path classification, Python, JavaScript, shell, and filename-only identity and merge behavior. The native gate port must reuse the Rust extractor from this advisory. Keep the historical gate and GO Python source and tests frozen. Share the native PR-body and GO-REQ fact rendering through the successor to `go_key_block`.

## Tests

- `train_reports_lane_only_tests_dropped_by_sync_or_resolution` drives the real Rust advisory against an inherited sync with the loss before the pinned tip and against a train resolution after a pinned tip. The same bound report drives both consumers and carries the full dropping SHA, part and identity while preserving a zero gate exit for an otherwise valid fixture.
- `train_facts_show_an_empty_report_for_retained_or_restored_tests` checks kept, restored, renamed, excluded and landing-base cases, with a separate unavailable result for a stale snapshot or unreadable object.
- Preserve `rust_test_inventory_matches_the_cargo_test_harness` in `rust/pg-spawnd/tests/land_test_drop.rs:98`. Use the actual built binary. The common report contract has `head`, `status`, `drops` and `error`, with row fields `part_pr`, `part_head`, `path`, `test_name`, `file_evidence` and `removal_commit`.
- Verify both native consumers through authorized caller fixtures. Use `rust/plangraph-cli/tests/landing_report.rs` as the existing GO placement fixture and preserve the GO-KEYS, timeline, and PLAN assertions when the Rust caller is available.

## Non-goals

Keep the current mandatory gate and base-test protection. One advisory serves both item keys. Source for frozen callers is read-only under D-7207.

## Acceptance

Run `cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test land_test_drop` for the report and inventory. Before activation, confirm the Gate-Edit grant and amend the canonical card with the verified Rust consumer files and their executable gate and GO tests. The final deployed check compares the gate advisory and GO fact for the same head against the independently inspected Git history.

## Open questions

- Can both native callers receive the existing pinned train snapshot? Use it where available. Otherwise require one typed snapshot from the same train producer before activating either consumer. Default to using the pinned snapshot and hold activation on a missing caller port.
