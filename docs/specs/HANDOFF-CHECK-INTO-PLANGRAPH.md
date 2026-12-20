# HANDOFF-CHECK-INTO-PLANGRAPH

plan_source: Keeper digest and D-5820, D-5648 and D-5668 require the tool to work without a router data checkout.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 7b5aeac1099e562cc2341c3ba0199a85beca4a5e7e0bce90a7c0e303b9f5be7b

tree SHA-256: fce7d7bdacf2bc0c7c232e8aed2daf7d4f4cd6070b8df311e349d70d7152a1b2

evidence_after_deploy: On a registered host without a router checkout, verify the installed checker, a valid ready marker, a rejected bad card and an idempotent worklog retry.

## Objective

Ship one native handoff checker that satisfies the existing ready command everywhere the context guard runs.

## Decision sources

D-5820 moves the checker to the code repository and removes the need to clone router data onto a work host. tools/hooks/context_guard.py::cmd_ready looks up AUTOOS_HANDOFF_CHECK or handoff-check on PATH and enforces a bounded check before writing a marker. The current donor router/bin/handoff-check::check_text, check_children, check_in_flight and log_done define card semantics. Reuse the six fixed headings, 40-line limit, section/refusal rules, Done line evidence and date validation, and agreement of In flight children with actual spawn or session state. Use trusted host registry data and existing run/status records for remote readers. A reachable remote reader may consult only a registered target and existing evidence paths. Missing or unreachable evidence yields the donor-compatible coverage/refusal result, never a fabricated child or success.

## State and ownership

The checker reads bounded Markdown, status and run evidence. Preserve exit 0 for valid, 1 for refused or failed evidence/logging, and 2 for usage. Print field-specific reasons without exposing private card or child-log contents. The optional log writes Done records only after validation. Keep the existing FLEET_WORKLOG override, append format and normalized Done identity. Validate the previous accumulation, lock around read/dedupe/append, persist only unseen records, and guarantee retries do not append duplicates. The guard remains responsible for busy state, snapshots and ready markers. A checker failure writes no ready marker.

## Call paths

Add the Rust binary handoff-check beside the published plangraph artifacts and install via deploy/manifest.toml on registered guard hosts, with the same executable name and argv on Unix and Windows. Refactor rust/plangraph-cli/src/host_sync.rs::sync so handoff-check points to the current manifest-installed binary even if PATH already resolves an old router symlink. Replace only an identifiable legacy link, fail visibly on a foreign earlier executable, and treat resume-digest/fleet-name through their existing independent resolution. Expose handoff-check CARD --check-card-json for the installed watchdog card-form check. It returns the validation reasons as a JSON array with no worklog writes. The donor watchdog currently imports check_card by name, so its deployment owner must switch that consumer to invoke this mode before removing the donor checker. A temporary donor compatibility shim is one call to the native command. Test the real watchdog-facing argv and cutover order before deleting the donor implementation. Keep the command named by the guard and the override contract. Update the fleet-handoff instructions to use PATH and run the published binary directly.

## Reuse

Use rust/plangraph-cli/src/handoff_form.rs::check_text for shared handoff form validation where the input contract calls for it. Keep fixed-card parsing distinct from full handoff form validation. Reuse the bounded host runner and registry in worker-core, native spawned-run status readers, and donor parity cases expressed in Rust integration fixtures. Preserve the existing invocation and timeout in context_guard.py.

## Tests

- handoff_check::published_binary_matches_card_and_worklog_contract drives the actual binary with valid, malformed, incompatible-date and stale in-flight fixtures, includes local and fake remote child sources, and proves concurrent duplicate Done writes collapse.
- host_sync::checker_is_native_without_router_checkout drives host sync with a missing data checkout, a legacy symlink and a foreign executable on PATH. Preserve resume-digest and fleet-name diagnostics.
- handoff_ready_fixture::uses_installed_native_checker creates a ready fixture with the built checker and no router-data binary. A failed check leaves no marker. Success produces one with the existing timeout and marker fields.

## Non-goals

The oversight inbox's separate plangraph oversight handoff-check and ready snapshot semantics are outside this item.

## Acceptance

Run the card command, check deploy manifest staging on Unix and Windows, and demonstrate guard-ready rejection and success from a fixture with no router data checkout. Confirm a repeated --log run produces zero new entries.
