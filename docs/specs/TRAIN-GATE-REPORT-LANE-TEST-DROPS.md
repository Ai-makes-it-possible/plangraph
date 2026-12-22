# Report the same lane-only test drops in the train gate and GO request

plan_source: Supplied keeper item `plangraph:TRAIN-GATE-REPORT-LANE-TEST-DROPS`, depends on the shared advisory from `plangraph:LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED`.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 5e208e1d07f1b84e44585f406d8f02efb34fff320cfd6375a98b23900b2231c3
tree SHA-256: a594e24c937f9a7d525515471b0005dcec96709cc004d79ba24c14fc0c7f3326
evidence_after_deploy: Use the same receipt as the canonical spec and verify that the gate and GO request name the same dropping commit for the same train head.

## Objective

Expose the canonical lane-only advisory through the Rust train gate and GO request entry points.

## Decision sources

Use the report from [LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED](LE-INHERITED-LANE-SYNC-TEST-DROP-UNCHECKED.md) and the frozen included part heads from `rust/plangraph-cli/src/land/train.rs::Manifest`. `rust/plangraph-cli/src/land/cut_gate.rs::check` runs the base-pinned mandatory gate. `tools/merge_batch_util.py::go_key_block` supplies the existing GO facts used by `tools/merge_batch_land.py::cmd_go_req`. Require routing's Gate-Edit grant for the gate scope before implementation.

## State and ownership

Bind the manifest base and candidate to the resolved Git revisions. Use the included PR numbers and heads from that manifest in both calls. Missing or stale report evidence is an advisory unavailability. Produce a fresh report from immutable history and leave the mandatory gate result intact. The GO adapter reads and writes a single request line and has no publishing or approval authority.

## Call paths

- Add optional `--manifest FILE` to `plangraph land-train cut-check` via `rust/plangraph-cli/src/land/cut_gate.rs::run_cli`. Run the current pinned mandatory gate on the original exact base and head. With a manifest, emit the shared advisory on stderr on both success and refusal while retaining the original exit result. Calls without the flag keep their existing behavior.
- Add `plangraph land-train go-req-report --repo DIR --manifest FILE --request-file FILE` in `rust/plangraph-cli/src/land/cli.rs::run_inner`. Accept the assembled request from the existing GO formatter as an input, verify its unique head matches the manifest, and insert the canonical compact `TEST-DROP` fact immediately before its unique PLAN block. Retain the original GO-KEYS, GO-DEFERRED, timeline and migration fields. Reject a stale, ambiguous or already annotated request. A valid request with unavailable report inputs carries an explicit unavailable advisory. Emit the result to stdout for the authorized orchestration caller to use.

## Reuse

Use the public `pg_worker_core::test_drop` API delivered by the prerequisite. Share manifest validation and rendering between the two commands in a single Rust adapter. Preserve the frozen GO formatter and mandatory gate as existing callers. This card adds the read-only Rust GO reporting step and the optional Rust train-gate advisory without replacing the mandatory gate.

## Tests

- New `cut_check_test_drop_preserves_gate_exit` in `rust/plangraph-cli/src/land/cut_check_tests.rs` (changed file) drives the actual cut-check entry with a pinned gate, a pre-tip loss and an invalid range. Assert unchanged mandatory accept/refuse statuses with the advisory enabled and disabled.
- New `go_request_test_drop_matches_cut_check` in `rust/plangraph-cli/tests/landing_report.rs` (changed file) calls both installed Rust CLI consumers against one local Git train and a request with GO-KEYS, timeline, migration and PLAN. Assert identical JSON and exact head, part, identity and dropping SHA. Cover empty and unavailable advisories and refuse a request bound to another head. Preserve the existing formatter fixture unchanged.

## Non-goals

The canonical report and test inventory belong to the prerequisite. Python, workflow configuration and the protected merge queue remain outside this change.

## Acceptance

Run both card targets and require both named fixtures to execute. Keep the GO request and gate advisory for the same pinned head. Use the reporting step in a live train only after routing records the grant and enables that caller.

Before dispatch, derive each docs-map filename from the exact source path in its tree row and resolve the placeholder in the executable card and matching tree (`CONTRIBUTING.md:517`). The public specs retain the descriptive placeholders. A placeholder is a planning reference and grants no write access.
