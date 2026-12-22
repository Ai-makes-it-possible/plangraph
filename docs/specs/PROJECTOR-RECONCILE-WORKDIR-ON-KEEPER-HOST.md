# PROJECTOR-RECONCILE-WORKDIR-ON-KEEPER-HOST

plan_source: keeper digest for plangraph:PROJECTOR-RECONCILE-WORKDIR-ON-KEEPER-HOST, writer brief fs1-1124
base commit: f8321a75122029dd7e6daf3793fbce4662d71e07
card SHA-256: a915232b5744393732db21e87436727d0e5535184a101bb6be430324f380633e
tree SHA-256: d7991ebd293eda921d08ef6f7bfeaa27afa184dfa237b4730068eefabea23f03
evidence_after_deploy: The host-sync receipt that removed the unit and `systemctl --user --failed` without it.

## Objective

Take the projector reconcile unit out of the release so no release leaves it failed. Host-sync removes its files.

## Decision sources

The unit named a working directory that exists on no host (exit 200/CHDIR) and ran Python, frozen by D-7207. The writer brief allows retirement with a reason. This replaces the earlier park design.

## State and ownership

`rust/plangraph-cli/src/deploy_manifest/retired.rs::RETIRED_UNIT_FILES` is the one list of removed unit files.

## Call paths

E1 host-sync: `rust/plangraph-cli/src/host_sync_release/units.rs::remove_retired` disarms and deletes, `reset_missing` clears the failed state.

## Reuse

The existing retirement path of D-7331.

## Tests

`tests/host_sync_rollout/manifest_units.rs::release_disarms_installed_retired_landing_timer` covers disarm and reset; `deploy_manifest` tests cover coverage of the remaining units.

## Non-goals

Porting the reconcile to Rust. Changing the continuous plangraph-projector service.

## Acceptance

After host-sync the unit is absent and not failed. `docs/projector.md` names the hand-run command.
