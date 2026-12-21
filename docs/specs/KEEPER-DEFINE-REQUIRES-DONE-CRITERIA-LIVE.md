# KEEPER-DEFINE-REQUIRES-DONE-CRITERIA-LIVE

- plan_source: Keeper item `plangraph:KEEPER-DEFINE-REQUIRES-DONE-CRITERIA-LIVE` (controller Keeper digest and imported verification spec at 970dbc7cb).
- base commit: `e75569ca3`.
- card SHA-256: `01deef9b63b0e51f7913056a71d924258f2b4a34ac43268402e9df3f10cc8acd`.
- tree SHA-256: `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy: Record the active service invocation and checkout revision, timestamped audit output, and owner disposition for each confirmed exception. A final successful audit has zero such exceptions.

## Objective

Verify that the running Keeper requires lane done criteria and that its production audit has no unresolved open lanes lacking them.

## Decision sources

Direct and batch create reject a lane with null, empty or whitespace criteria. Editing an existing lane cannot empty its criteria. Legacy import can retain historical blanks. Audit candidates are the returned project stubs with open state and a missing `done_criteria` field. Read each by key to confirm it is an open lane and resolve its owner. Aggregate counts include other states (`src/plangraph/keeper/store_create.py::create_items`, `src/plangraph/keeper/store_create.py::edit_definition`, `src/plangraph/keeper/audit_meta.py::missing_for`, `src/plangraph/keeper/audit_meta.py::build`, `tests/test_keeper_why_how.py::test_legacy_import_keeps_a_lane_without_done_criteria`).

## State and ownership

The auditor reads the running unit, its actual checkout revision and both guards at that revision. Fetch the complete audit report through authenticated online read access and route each confirmed exception to its owner. Owners amend through the normal definition path. Rerun after corrections and record new totals. Missing, partial or malformed output fails the audit (`deploy/systemd/plangraph-keeper.service`, `src/plangraph/keeper/store_input.py::_check_criteria_amendment`).

## Call paths

Run the existing targeted create, batch apply and edit refusal tests. Then run `pg --json audit-meta --project plangraph` and `pg --json show KEY` using the authorized production reader (`src/plangraph/keeper/cli_audit_meta.py::cmd_audit_meta`, `src/plangraph/keeper/store_read.py::show`).

## Reuse

Use the existing audit and definition fixtures and production reads. D-7207 leaves those tests frozen.

## Tests

The three selected cases in `tests/test_keeper_why_how.py` already pass on the pinned base. They cover refusals and valid controls. The independent live check fails for a stale invocation or any confirmed open lane missing criteria.

## Non-goals

Source edits, service restart, new fixtures or production writes by the auditor.

## Acceptance

Run the card check and verify the three selected cases executed. Record the deployed guard and full production audit with the required zero count.

## Imported design notes

Source `970dbc7cb`. Preserve the original verification-only scope and per-row kind check. The native startup wrapper now owns the running revision readback (`docs/keeper-operations.md`).
