# Bind writer launches and handoffs to the existing fleet roster

plan_source: Supplied item `plangraph:WRITER-BATCH-LEDGER-ENFORCED`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 758f002636f78a1ce9554cc72893024e7af15c0308710061f1d88c902747a53c
tree SHA-256: a90f52f95a7cb4f3f8c9f48b780bd768be98b5730053b920dbfec78cd043045b
evidence_after_deploy: After a handoff, record the successor's fix sent to the original writer and confirm that no writer of the merged batch remains live after ten minutes.

## Objective

Require a batch key for writer launch and show each live writer and its batch in the roster used to validate handoffs.

## Decision sources

Use typed batch key, launch identity, parent session, role and current owner host. `rust/pg-spawnd/src/session/external_run.rs::register` supplies durable fleet launch records. `rust/pg-spawnd/src/records_ps.rs::list` joins local and remote rows. `rust/plangraph-cli/src/handoff_form.rs::check_text` already validates the Writers section. Read the merge receipt at the protected base with exact batch and head attribution before checking retirement.

## State and ownership

Use existing run records as the ledger and dedupe owner rows and remote receipts. A host with unavailable inventory makes the view incomplete. A retry or resume retains the persisted ownership. Duplicate launch goes through existing lane and batch checks and records an authorized override with owner and reason. After exact merge confirmation, use `rust/plangraph-cli/src/landing_hosts.rs::stop_writers` to send scoped stop requests to each verified owner. Preserve owner-local validation and read back termination before settling that owner. The successor consumes the saved child identity to send a fix.

## Call paths

Require a verified card and batch key before local or forwarded fresh writer launch. Retain the verified value on resume. Project batch and owner host in the existing fleet listing. After static form checks, the handoff command compares its Writers entries to exact live writer IDs and batches scoped to the departing parent. Exercise the installed handoff door after the external wrapper contract is confirmed.

## Reuse

Use owner projection, existing launch records, `rust/pg-spawnd/src/native_batch_admission.rs`, session restart and cleanup. Keep the fixed handoff structure from `skills/fleet-handoff/SKILL.md`.

## Tests

- `writer_batch_ledger_refuses_writer_launch_without_card_or_batch` uses local and remote fixtures and a verified resume.
- `writer_batch_ledger_lists_live_writers_with_batch_and_host` includes a remote owner and its origin duplicate.
- `writer_batch_ledger_refuses_duplicate_batch_without_reason` verifies an applied reason in the admitted record. Explicitly list and dispatch these launch and duplicate cases under `writer_batch_ledger_launch` in the `harness = false` target (`rust/pg-spawnd/tests/fleet_launch_parity.rs:52`, `:70`, `rust/pg-spawnd/Cargo.toml:66`).
- `handoff_writer_roster_fails_for_unlisted_live_child` covers an omitted, stale or misattributed child, an unknown host and a complete handoff.
- `writer_batch_ledger_retires_only_the_merged_batch_owners` tests settlement against matching, unrelated and stale owner records.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/pg-spawnd/tests/fleet_launch/records.rs` | changed | new `writer_batch_ledger_refuses_writer_launch_without_card_or_batch`, `writer_batch_ledger_refuses_duplicate_batch_without_reason` |
| `rust/pg-spawnd/tests/fleet_launch_parity.rs` | changed | new `writer_batch_ledger_launch` |
| `rust/pg-spawnd/tests/fleet_ps.rs` | changed | new `writer_batch_ledger_lists_live_writers_with_batch_and_host` |
| `rust/plangraph-cli/src/handoff_form_tests.rs` | changed | new `handoff_writer_roster_fails_for_unlisted_live_child` |
| `rust/plangraph-cli/tests/landing_hosts.rs` | changed | new `writer_batch_ledger_retires_only_the_merged_batch_owners` |

## Non-goals

No second tracking service. Any deployed external wrapper change belongs to the repository that owns that wrapper.

## Acceptance

Run the card commands in order. Require the custom harness listing to include `writer_batch_ledger_launch: test` and the exact run to print its success marker only after both launch cases execute. For the attended handoff, keep the original writer identity, matched batch, successor fix receipt and ten-minute retirement evidence.

## Open questions

- Which deployed handoff door enforces the check? The options are the installed Rust form check, or the data-side wrapper forwarding to that check by a companion change. The proposed default is Rust entry point with the separate forwarding change if needed.
- How should a legacy live writer without a batch appear? The options are require attended reconciliation, or accept a verified binding from its launch record. The proposed default is use verified legacy evidence where it exists and require reconciliation otherwise.
