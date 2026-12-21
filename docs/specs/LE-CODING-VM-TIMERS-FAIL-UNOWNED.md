# LE-CODING-VM-TIMERS-FAIL-UNOWNED

- plan_source. Supplied keeper digest for `plangraph:LE-CODING-VM-TIMERS-FAIL-UNOWNED`.
- base commit. `38e38aaee`.
- card SHA-256. f4e1ab5f831783b516ea23c05438dcef10741904732ee87e6913b8f322544260
- tree SHA-256. 50e1d63726ac06600e10277eb65f6f42d5e5c4c7cc66226c56d93dfbc71a1816
- evidence_after_deploy. Collect 24 hours of readback for reconcile, worker liveness and install-check, with a success or named failure and owner-delivery receipt for each exercised path. Read back the host-readiness tools, authentication check and installed trust probe separately.

## Objective

Route actionable unit failures to manifest owners and preserve bounded recovery for the three reported unit paths.

## Decision sources

D-7045 and D-7047 name the failure and rollout constraints. Main counts pending refreshes (`rust/plangraph-cli/src/merge_close_unit.rs:159`), distinguishes permanent refusal from delivery failure (`rust/pg-spawnd/src/worker_liveness.rs::deliver`) and emits input failures in `rust/pg-spawnd/src/install_check.rs::execute`. Add a typed optional `owner` field to the unit and binary/check manifest records, with role validation and required presence on the four covered entries. Existing entries without owner stay valid. Check-install remains a transient release check attributed through the binary/check entry. Before dispatch, routing must name the owner roles and confirm the managed Codex executable path. A persistent check-install unit is a separate scope decision, with its manifest, unit, installer and test paths reviewed together.

## State and ownership

The deployment manifest owns a validated unit-to-role mapping. Keep pending refresh progress under its current generation owner; take over only an expired generation after ownership checks, and keep a bounded wait for a valid owner. Alert delivery persists a deduplication key and acknowledges or quarantines a named entry. An unavailable sink leaves a visible pending record and no false acknowledgement. Installation failures report a named cause and preserve the check’s exit status.

## Call paths

E1. Scheduled reconcile uses the validated manifest owner projection after bounded refresh recovery. B1. Worker liveness records the outbox name and Keeper acknowledgement or refusal, then delivers terminal failures through the same owner projection. X1. The check-install dispatcher invokes the installed manifest owner projection and preserves the exit-2 diagnostic. X2. Host readiness keeps the existing Python service entry point. Render the managed executable PATH entry and a readiness-binary installation check from the manifest, so tools, login and trust resolve independently. All four paths use the same terminal-failure delivery projection and existing outbox retry.

## Reuse

Use `rust/plangraph-cli/src/deploy_manifest/mod.rs::Manifest::parse` inside the CLI crate. Add a read-only `plangraph deploy-status --owner ENTRY` projection to the existing report dispatcher at `rust/plangraph-cli/src/main.rs:265`, with the canonical owner and current manifest identity. `pg-spawnd` callers invoke this installed command rather than importing a private crate module or reparsing TOML. Preserve the existing refresh/streak protocol, worker alert outbox and check-install validation. Retain D-7047's single-host canary before wider rollout.

## Tests

- E1 · new · `rust/plangraph-cli/tests/reconcile_unit_ownership.rs` · `reconcile_unit_waits_for_live_refresh_and_alerts_owner_on_terminal_failure`. Drive live pending, recoverable expired generation and terminal failures with a manifest fixture; assert bounded success or cause and resolved owner.
- B1 · new · `rust/pg-spawnd/tests/worker_liveness_ownership.rs` · `worker_alert_ack_or_refusal_names_alert_and_manifest_owner`. Drive success, permanent refusal and unavailable Keeper. Assert named outcomes, owner notification and correct outbox retention.
- X1 · new · `rust/pg-spawnd/tests/install_check_ownership.rs` · `check_install_exit_two_explains_failed_proof`. Exercise the installed command via the CLI fixture with missing and wrong build inputs. Check exit and bounded cause.
- X2 · new · `rust/plangraph-cli/tests/host_readiness_unit_ownership.rs` · `host_ready_service_resolves_configured_codex_and_installed_probe`. Validate the manifest dependency and rendered service invocation against a fixture where the Codex executable is outside default PATH.

## Non-goals

Preserve reconcile refresh budgets and verified deployment checks. Keep host provisioning and credential material outside unit logs.

## Acceptance

Run the card check. Before dispatch record the agreed four owner roles and managed executable location. Read back the transient check-install attribution as well as the three installed service paths.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
