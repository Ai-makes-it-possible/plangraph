# KEEPER-SECRETS-SEPARATE-ACCOUNT

- plan_source: Keeper item `plangraph:KEEPER-SECRETS-SEPARATE-ACCOUNT` (Keeper digest and SANDBOX-CREDENTIAL-ISOLATION slice).
- base commit: `e75569ca3`.
- card SHA-256: `086088f589204fdead1a003bea365408fcb3aec7a9ae66d7de768bf59045abd9`.
- tree SHA-256: `db822df73a659d3b957a154422126373e2258fc4b3dc2940cc9622ecb71c5638`.
- evidence_after_deploy: Record service UID, modes, denied agent reads with errno only, successful scoped reader, claim and define checks, and verification that the former user service is stopped.

## Objective

Run Keeper under a dedicated Unix identity whose private service inputs are inaccessible to agent accounts while authorized Keeper calls continue.

## Decision sources

The pinned unit is installed through a user-manager manifest entry. A regular user manager cannot switch UID with `User=`. Install `plangraph-keeper.service` with `User=plangraph-keeper` and `Group=plangraph-keeper`. The account is static with no interactive shell and no agent group membership. Put immutable build and checkout files under the admin-owned `/usr/lib/plangraph/keeper` release root, with `current` pointing to the activated release and the binary at `current/bin/plangraph`. Set `WorkingDirectory` to `/usr/lib/plangraph/keeper/current` and Python module root to its `src` directory. Use `/etc/plangraph/keeper` for service configuration, `keeper.json` and `hosts.json`, with private service inputs in its `private` directory. Use `StateDirectory=plangraph-keeper` for mutable state, with the systemd system-manager root `/var/lib/plangraph-keeper`, and resolve the merge-close cursor beneath it. Preserve the earlier intent of the PG_TOKEN_FILE and DSN file settings by pointing them at the private service inputs only. In the existing manifest entry set `scope = "system"`, reusing `deploy_manifest::UnitEntry::scope`. Executable, checkout, registry, interpreter and configuration must be outside agent-writable control and their parent paths protected. Keep the current endpoint and token roles. Maintain a separate reader credential for agent read-only access, delivered through an agent-readable file. Keep normal claim and define calls under their existing authorized principals (`deploy/systemd/plangraph-keeper.service`, `deploy/manifest.toml:182`, `docs/keeper-operations.md:435`). [systemd.exec identity and directory directives](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#User=)

## State and ownership

The authorized host administrator provisions the account and stages a private directory mode 0700 and files mode 0600. Use a restrictive service umask. Transfer state, database configuration and privileged tokens using procedures that keep values out of arguments, logs and receipts. Ensure privileged copies are gone from agent-managed locations and revoke privileged credentials that agents could previously access and issue replacements through the authorized workflow. Stage and verify service-owned paths, stop the old service, start the new manager instance and verify health and its invocation before declaring cutover. For subsequent releases restore the saved system drop-in and prior trusted release pointer, reload the system manager and restart the previous system invocation. Keep the separate account and private paths on rollback. On initial cutover, pre-stage the old approved executable and configuration in the trusted system layout as the rollback target. If no such target can be staged, refuse before stopping the user unit. A failed system cutover never enables, starts or recreates the former user-manager unit. Leave exactly one server bound to the configured endpoint.

Reuse `rust/plangraph-cli/src/keeper_deploy.rs::Deploy::restore` and `rust/plangraph-cli/src/keeper_deploy/startup.rs::verify` during cutover.

## Call paths

Make the existing deploy/restart/readback commands select Keeper scope from the deployed manifest and use it for writes, daemon reload, restart, status and journal probes. Preserve the legacy user-manager branch only while the installed manifest says user. The host administrator invokes the existing `plangraph keeper-restart --deploy CONFIG` from an already privileged session. The protected config supplies the selected release roots and system scope. The schema restart form uses the same scope and privilege check. Require effective UID 0 for system mutation, before opening the deployment journal for writing. An unprivileged client returns an administrator-action-required refusal. The program invokes `systemctl --system` directly and `journalctl --system --unit plangraph-keeper.service` for invocation-scoped verification, with no internal elevation and no new sudo or policy rule. Install the base unit under `/etc/systemd/system` and the managed drop-in at `/etc/systemd/system/plangraph-keeper.service.d/10-plangraph.conf`, both admin-owned. Stage and restore the drop-in only there for system deployments. Any separate user spawner restart stays with its existing operator identity and workflow. The native Keeper system deploy must not call the user-manager spawner restart from its root session. Make the generic landing installer refuse the manifest's system-scoped Keeper family with the protected administrator path named, before staging any user-unit files. Host approval under router rule 3.14 is required for the cutover itself (`deploy/manifest.toml`, `rust/plangraph-cli/src/keeper_deploy.rs::ctl`, `rust/plangraph-cli/src/keeper_restart.rs`).

## Reuse

Keep the existing native startup wrapper, health readback and Keeper authorization. Scope Rust changes to unit-manager selection and path settings. No credential value belongs in fixtures.

## Tests

`system_keeper_uses_protected_paths_and_consistent_manager` drives the installed deployment and restart entry points with systemctl and journal fixtures and verifies the effect of system scope, upfront unprivileged refusal, trusted release and exact drop-in path, manager-consistent restart/readback and initial and subsequent rollback without a user-manager start. Verify that privileged inputs are read from protected files. On the authorized host attempt to open both privileged inputs as the agent UID and record permission denied without reading content. Exercise scoped reader access and claim/define under the correct principals with an approved disposable item.

## Non-goals

Keep system privilege outside the CLI and use the current Keeper authorization, database and endpoint policy.

## Acceptance

Run the card test and capture the live receipt above. Successful read and authorized write controls, permission-denied agent checks and separate effective UIDs are all required.

## Review r1 muse

PATH. The account, protected roots, manifest scope, drop-in, effective UID and manager-specific commands are pinned. STATE. The rollback target stays inside the system service layout, including the first cutover.
