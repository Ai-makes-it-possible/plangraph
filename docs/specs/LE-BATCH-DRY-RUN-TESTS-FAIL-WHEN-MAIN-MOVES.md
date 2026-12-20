# LE-BATCH-DRY-RUN-TESTS-FAIL-WHEN-MAIN-MOVES

- plan_source: Attended batch b3-1093, draft PR #1534, D-7207 and D-852.
- base commit: 67e36ec5b79bc974c16e8be4091451616ff2757d
- card SHA-256: 57554bac1d5a7a16c082a0ebc57d4a6e5b3d24da5e952451d46723e24e79e8cf
- tree SHA-256: d1a853601d84709c7ab01f50f9679dbc8ee215b068c08190952d580472bd1f5c
- evidence_after_deploy: Record the two Rust test summaries and the exit-4 freshness result.

## Objective

Keep the batch dry-run tests independent of the working repository's moving main branch.

## Decision sources

Draft PR #1534 identifies the affected cases. D-7207 requires Rust tests and deletion-only Python edits. D-852 preserves the assertions, including live apply in the mixed cases. The freshness check intentionally fetches the tool checkout's origin before validation (`rust/plangraph-cli/src/apply_batch_dry_run.rs::validate`).

## State and ownership

Each fixture owns a temporary origin with one main commit and a clone with the existing checkout policy and scripts. The exit-4 test alone advances its origin. Stateful tests use a disposable or explicitly authorized test database and an isolated Keeper schema (`rust/plangraph-cli/tests/apply_batch_freshness.rs::Fixture::new`, `tests/keeper_util.py::World`).

## Call paths

Run the actual binary and the documented Python compatibility entry. Use the latter for live apply in the mixed cases (`tools/apply_batch.py::main`). The offline plan must report a zero freshness distance (`rust/plangraph-cli/src/apply_batch_dry_run/checkout.rs::report`).

## Reuse

Share the private origin setup across the existing Rust test targets. Use the existing Keeper test world and actual HTTP API for preview and live apply, and keep the audit skeleton generator in the test path (`tests/keeper_util.py::World`, `src/plangraph/keeper/api.py::make_server`, `src/plangraph/keeper/audit_meta.py::write_skeleton`).

## Tests

The offline fixture checks the full indexed plan, pin mismatch, queue silence, invalid keys, malformed operations, priorities, definition guards, split advice and standalone script imports. The stateful fixture checks that dry-run and invalid apply leave Keeper state intact, that the dependency preview preserves the title and event count, and that live apply persists the authorized criteria amendment. The generated-skeleton preview leaves the missing criterion unset (`tests/test_apply_batch.py::test_criteria_amendments_report_all_invalid_fields_during_apply_and_dry_run`, `tests/test_apply_batch_precondition.py::test_preview_prints_dropped_dep_and_writes_nothing`, `tests/test_keeper_audit_meta.py::test_skeleton_passes_the_batch_applier_and_dry_run`).

## Non-goals

Production validation, report semantics and exit codes are outside the test port.

## Acceptance

Run the card's two Rust test targets. The fixed-origin assertion fails against the old remote-less fixture. With the new fixture it reports zero missing commits, while a deliberately advanced origin still produces exit 4 (`rust/plangraph-cli/tests/apply_batch_freshness.rs::checkout_behind_refuses_unless_allowed`).
