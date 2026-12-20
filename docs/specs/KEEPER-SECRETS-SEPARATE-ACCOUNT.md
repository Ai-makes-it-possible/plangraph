# KEEPER-SECRETS-SEPARATE-ACCOUNT

- plan_source: Keeper item `plangraph:KEEPER-SECRETS-SEPARATE-ACCOUNT` (Keeper digest and SANDBOX-CREDENTIAL-ISOLATION slice).
- base commit: `e75569ca3`.
- card SHA-256: `9ea0d1eba196163ab5a919c1bc1d3ef9303cbce12ddcd6efca4bb8e8af492a13`.
- tree SHA-256: `a8f45e36111cc6af2b93b243f5201901add7476269fb9ea9442ff003cb69f99c`.
- evidence_after_deploy: Record service UID, modes, denied agent reads with errno only, successful scoped reader, claim and define checks, and verification that the former user service is stopped.

## Objective

Run Keeper under a dedicated Unix identity whose private service inputs are inaccessible to agent accounts while authorized Keeper calls continue.

## Decision sources

The pinned unit is installed through a user-manager manifest entry. A regular user manager cannot switch UID with `User=`. Install the same Keeper unit under the system manager and set a dedicated static, non-login Keeper service identity. Use administrator-supplied root-owned or service-owned service paths. Executable, checkout, registry, interpreter and configuration must be outside agent-writable control and their parent paths protected. Keep the current endpoint and token roles. Use the existing PG_TOKEN_FILE and configured DSN file inputs with paths readable only by the service identity. Maintain a separate reader credential for agent read-only access, delivered through an agent-readable file. Keep normal claim and define calls under their existing authorized principals (`deploy/systemd/plangraph-keeper.service`, `deploy/manifest.toml:182`, `docs/keeper-operations.md:435`). [systemd.exec identity and directory directives](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#User=)

## State and ownership

The authorized host administrator provisions the account and stages a private directory mode 0700 and files mode 0600. Use a restrictive service umask. Transfer state, database configuration and privileged tokens using procedures that keep values out of arguments, logs and receipts. Ensure privileged copies are gone from agent-managed locations and revoke privileged credentials that agents could previously access and issue replacements through the authorized workflow. Stage and verify service-owned paths, stop the old service, start the new manager instance and verify health and its invocation before declaring cutover. If checks fail, stop the new unit and restore the last usable deployment through the administrator without reopening agent access to private files. Leave exactly one server bound to the configured endpoint.

Reuse `rust/plangraph-cli/src/keeper_deploy.rs::Deploy::restore` and `rust/plangraph-cli/src/keeper_deploy/startup.rs::verify` during cutover.

## Call paths

Make the existing deploy/restart/readback commands use the chosen manager consistently, including drop-ins, daemon reload, invocation and log checks. Preserve the user-manager path until the authorized migration. The system path is invoked by the authorized service administrator. Update the manifest so the generic user deploy does not recreate an agent-owned Keeper. Host approval under router rule 3.14 is required for the cutover itself (`deploy/manifest.toml`, `rust/plangraph-cli/src/keeper_deploy.rs::ctl`, `rust/plangraph-cli/src/keeper_restart.rs`).

## Reuse

Keep the existing native startup wrapper, health readback and Keeper authorization. Scope Rust changes to unit-manager selection and path settings. No credential value belongs in fixtures.

## Tests

`system_keeper_uses_protected_paths_and_consistent_manager` drives deployment and restart with fixture systemctl and journalctl and verifies the unit, trusted executable tree, correct service manager and rollback readback. Verify that privileged inputs are read from protected files. On the authorized host attempt to open both privileged inputs as the agent UID and record permission denied without reading content. Exercise scoped reader access and claim/define under the correct principals with an approved disposable item.

## Non-goals

A broad sudo rule, an agent-writable executable for the service account, replacing Keeper authorization, rotating unrelated credentials, or changing database or endpoint policy.

## Acceptance

Run the card test and capture the live receipt above. Successful read and authorized write controls, permission-denied agent checks and separate effective UIDs are all required.
