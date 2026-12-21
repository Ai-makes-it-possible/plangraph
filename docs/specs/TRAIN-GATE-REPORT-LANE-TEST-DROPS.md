# Report lane-only test losses in the commit gate and GO request

plan_source: Supplied item `plangraph:TRAIN-GATE-REPORT-LANE-TEST-DROPS`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: b7ac8c2254484d07dddf5cf0b2cb6c3a317ad096eecf92a4d6f06b5df5621e71
tree SHA-256: be855245a126bed72d7c79a4c6af9b4db385570950a17aee075fc3501e74e946
evidence_after_deploy: For the next authorized train, retain the gate output and GO request for the same full head, including a matching fact for every drop.

## Objective

Report the same head-bound lane-only test losses in both the commit gate and the GO request while preserving the gate result.

## Decision sources

The supplied item and `lessons/catalogue.jsonl:218` authorize a warn-only report. Read the exact base, recorded parts and candidate head from the pushed train snapshot. `rust/plangraph-cli/src/land/train.rs::Manifest` carries heads and merge/resolution bindings. `tools/merge_batch_util.py::active_train` and `tools/merge_batch_land.py::cmd_go_req` already pin the pushed head. Gate-Edit authority is required for `tools/ci_commit_gate.py`. Consult its `GATE_PATHS` and `AUTH_DOOR_PATHS` at the authorized base.

## State and ownership

Compute a deterministic report from immutable Git objects. Key rows by candidate, original part PR and head, test identity and full dropping commit. Build the inventory from the path and name identities on the part's own history, using the same extraction semantics as `tools/ci_commit_gate.py::_test_names_from_content` and its file fallback. Exclude identities present at the landing base or restored at the candidate. Walk the recorded lane first-parent path and then the integration merge and resolution path. Use parent trees at inherited merges to detect the last present-to-absent transition, even when the test is already gone at the recorded part tip. Use manifest bindings to resolve ambiguous histories. If inputs or attribution are incomplete, emit a distinct diagnostic without changing the gate exit status. No mutable report is required.

## Call paths

In `tools/ci_commit_gate.py::main`, consume the same candidate and part inputs used for gate checking and print the report outside the violations list. In `tools/merge_batch_land.py::cmd_go_req`, preserve the existing CI, deployment, migration, timeline and PLAN facts. Render this report with explicit candidate binding immediately before PLAN. Share the Rust report implementation across both calls. Reconfirm the exact snapshot transport before dispatch.

## Reuse

Use the protected gate's merge/replay semantics in `tools/ci_commit_gate.py::_merge_removes_test`, `_names_at` and `_commit_removes_test` as the compatibility oracle. Read part identity from the manifest. Keep the Rust identity inventory reusable for the eventual gate port.

## Tests

- `lane_test_drop_at_inherited_sync_is_warn_only_in_gate_and_go` drives the gate and GO fixtures with the first drop already at the pinned tip. Assert the original part and full dropping merge.
- `lane_test_drop_at_resolution_names_full_commit` uses a fixture with a train resolution that drops a lane-added test. Both renderers report the same tuple and the gate exits zero.
- `lane_test_drop_ignores_kept_restored_and_landing_base_tests` covers a restore after an earlier loss, a kept test, and ordinary base test-removal handling.
- `lane_test_drop_rejects_stale_part_snapshot_without_changing_gate_status` binds both outputs to the tested candidate.

## Non-goals

Existing violations and the test-removal policy stay in force. Keep workflow and test files in Python frozen. D-7207 puts all reporting and formatting behavior in Rust. Any compatibility edit depends on a separately authorized D-7358 merge-unblock use, with no more than ten changed Python lines in that PR and only deletions or a single Rust invocation at each changed boundary.

## Acceptance

Run the card's Rust selection. The two production boundaries must exercise one report on a local Git train fixture. The future writer records the exact Gate-Edit grant, the approved boundary port and the first live evidence before closing.

## Open questions

- Which path binds the recorded parts into both consumers? The options are the pinned manifest already available to the caller, or a versioned snapshot emitted by the same train producer when the gate lacks the manifest. The proposed default is use the pinned manifest and verify its transport first.
- Is the Python call site eligible for the owner valve? The options are use a specifically authorized one-line bridge for each existing command, or schedule the Rust caller ports as prerequisites. The proposed default is caller ports first. If the existing deployment cannot supply the manifest through the chosen route, update the card before implementation.
