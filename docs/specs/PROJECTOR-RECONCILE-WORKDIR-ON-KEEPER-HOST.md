# PROJECTOR-RECONCILE-WORKDIR-ON-KEEPER-HOST

- plan_source. Item text for `plangraph:PROJECTOR-RECONCILE-WORKDIR-ON-KEEPER-HOST` in writer brief fs1-1124, SHA-256 38fb33e41b79daaad8768ec629727c6074a18cddad4ec670422dfd1677624586.
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. b800184da495c0eb27de54cc45486b6f31b3bc7d831ed22c05282d2bfb0bb47b
- tree SHA-256. 8344fb93c9af33992cda7a3d6b99657bf6ff2ca38df046da664ac97c4dd976e5
- evidence_after_deploy. The host-sync receipt that removed the unit and `systemctl --user --failed` without it.

## Objective

Take the projector reconcile unit out of the release so no release leaves it failed. Host-sync removes its files.

## Decision sources

The unit named a working directory that exists on no host (exit 200/CHDIR) and ran Python, frozen by D-7207. The writer brief allows retirement with a reason. This replaces the earlier park design.

## State and ownership

`rust/plangraph-cli/src/deploy_manifest/retired.rs::RETIRED_UNIT_FILES` is the one list of removed unit files.

## Call paths

- E1. Host-sync: `rust/plangraph-cli/src/host_sync_release/units.rs::install` removes the retired files and clears the failed state; `verify` rejects a receipt while it may remain.

## Reuse

The existing retirement path of D-7331.

## Tests

- X1. E1, changed. cargo target host_sync_rollout::manifest_units::release_disarms_installed_retired_landing_timer. Asserts B1's observable result.
- X2. E1, changed. cargo target host_sync_rollout::manifest_units::release_fails_while_a_removed_unit_may_stay_failed. Asserts B2's observable result.

## Non-goals

Porting the reconcile to Rust. Changing the continuous plangraph-projector service.

## Acceptance

After host-sync the unit is absent and not failed. `docs/projector.md` names the hand-run command.

| ID | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The retired files are disarmed, removed and their failed state is cleared. | X1 |
| B2 | E1 | A release that cannot list or clear a failed removed unit fails. | X2 |
