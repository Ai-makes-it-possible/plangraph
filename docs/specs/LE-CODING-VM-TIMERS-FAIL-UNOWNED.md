# LE-CODING-VM-TIMERS-FAIL-UNOWNED

- plan_source. Supplied keeper digest for `plangraph:LE-CODING-VM-TIMERS-FAIL-UNOWNED`.
- base commit. `38e38aaee`.
- card SHA-256. 1480ed0215f69f31e9e249c68d84a0e44b51d82d4528dd28c0ce51487d40beb8
- tree SHA-256. ea1dd799e55d2f5a506c424916bffc2233af23d097cacc173f5ad47e66ef4d61
- evidence_after_deploy. Collect 24 hours of readback for reconcile, worker liveness and install-check, with a success or named failure and owner-delivery receipt for each exercised path. Read back the host-readiness tools, authentication check and installed trust probe separately.

## Objective

Route actionable unit failures to manifest owners and preserve bounded recovery for the three reported unit paths.

## Decision sources

D-7045 and D-7047 name the failure and rollout constraints. Base already counts pending refreshes (`rust/plangraph-cli/src/merge_close_unit.rs:159`), separates permanent Keeper refusal from transient liveness delivery failure (`rust/pg-spawnd/src/worker_liveness.rs::deliver`) and emits usage/flag failures from `rust/pg-spawnd/src/install_check.rs::execute`. Keep those paths and add missing owner routing and readback. Treat the newer host-ready incident as a service environment and binary installation check.

### Open questions

- Q1. Which role owns each failure? Default: require explicit manifest owners for the reconcile, worker-liveness, check-install caller and host-readiness entries, confirmed by routing. Alternative: use service-group owners with an explicitly approved override. Do not infer principals from program names.
- Q2. Does check-install run as a transient release check or need a persistent unit? Default: keep the active release caller and supply its manifest attribution. Alternative: approve a persistent unit and add its deployment paths.
- Q3. How does the unit discover Codex? Default: use the supported host-readiness launch environment with an absolute configured executable or stable bin entry. Alternative: provision a managed executable at an existing unit PATH location.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

The deployment manifest owns a validated unit-to-role mapping. Keep pending refresh progress under its current generation owner; take over only an expired generation after ownership checks, and keep a bounded wait for a valid owner. Alert delivery persists a deduplication key and acknowledges or quarantines a named entry. An unavailable sink leaves a visible pending record and no false acknowledgement. Installation failures report a named cause and preserve the check’s exit status.

## Call paths

E1. Scheduled reconcile emits pending or terminal outcomes through the Rust unit runner; the three service entry points use the shared manifest owner resolution at their terminal failure. B1. Worker liveness keeps the alert filename and Keeper reply classification. X1. Actual check-install invocation produces a stable named failure line for exit 2. X2. The host-ready service starts with the managed tool path and installed probe binary, with independent tools, login and trust results. Preserve the existing Python entry point and its static deploy checks when applying the environment fix.

## Reuse

Use `rust/plangraph-cli/src/deploy_manifest/mod.rs::Manifest::parse` and the current refresh/streak protocol, plus the existing worker alert outbox and check-install input validation. Retain D-7047's single-host canary before wider rollout.

## Tests

- E1 · changed · `rust/plangraph-cli/tests/merge_close_scheduled.rs` · `reconcile_unit_waits_for_live_refresh_and_alerts_owner_on_terminal_failure`. Drive live pending, recoverable expired generation and terminal failures with a manifest fixture; assert bounded success or cause and resolved owner.
- B1 · changed · `rust/pg-spawnd/tests/worker_liveness.rs` · `worker_alert_ack_or_refusal_names_alert_and_manifest_owner`. Drive success, permanent refusal and unavailable Keeper. Assert named outcomes, owner notification and correct outbox retention.
- X1 · changed · `rust/pg-spawnd/src/install_check_tests.rs` · `check_install_exit_two_explains_failed_proof`. Exercise the installed command via the CLI fixture with missing and wrong build inputs. Check exit and bounded cause.
- X2 · changed · `rust/plangraph-cli/src/deploy_manifest/tests.rs` · `host_ready_service_resolves_configured_codex_and_installed_probe`. Validate the manifest dependency and rendered service invocation against a fixture where the Codex executable is outside default PATH.

## Non-goals

Preserve reconcile refresh budgets and verified deployment checks. Keep host provisioning and credential material outside unit logs.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Update the mapped reference docs and the capability entry, and add the item changelog fragment.
