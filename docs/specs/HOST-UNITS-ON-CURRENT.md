# Host units on the current release

- plan_source. plangraph:HOST-UNITS-ON-CURRENT, pipeline-plan-1092, D-7331.
- base commit. `76956b0489fa3f5dfd2a588bea92a342439e70b3`.
- card SHA-256. `a15264b9df7836919917279b83d3ec70a799a3575daa496f4cc7b0ae3e92b518`.
- tree SHA-256. `3445da7a8e520f8dec66589e4c791cfa7a6d099f82930c047d9ab9dd8092c384`.
- evidence_after_deploy. Rule 3.112 (D-7047) applies because activation starts timers. Release to the controller first. Read back the installed unit states, the feeder hold, and the next merge-close pass closing items. Roll out to the remaining worker hosts after this readback, with a separate authorization and readback for each host.

## Objective

Host sync brings the host's assigned user units to the pinned release and records their installation and activation disposition.

## Decision sources

- The committed `deploy/manifest.toml` owns the families, source names, scope, roles and enabled members. Apply `Manifest::units_for`, `UnitEntry::installed_enable_unit` and the deploy plan's existing exclusions for root-owned units, separately rendered output and templates that need an instance. Copy plain template files for configured hosts and leave instance activation to host configuration. See `rust/plangraph-cli/src/deploy_manifest/mod.rs::UnitEntry` and `rust/plangraph-cli/src/land/deploy_derive.rs::unit_family`.
- Resolve roles from `PG_HOST_ROLES`, the local `host-roles` file, then the local host's registry `env.PG_HOST_ROLES` when the first two are absent. Resolve the role file and registry inventory from the same Plangraph config directory. The registry role field is also the deploy plan's input. The controller's keeper role publishes snapshots and worker and WSL roles pull them (D-818, `docs/KEEPER.md:794`, `deploy/manifest.toml:249`). Keep the worker and WSL assignment. Filter explicit role mismatches in the deploy scan using the host's role map. An unknown host role remains an unresolved deployment requirement.
- Use the existing `feeder_off` check in `rust/worker-core/src/host_launch.rs:18`. With the marker present, install both feeder files, disable and stop its timer, and report `owner_hold`. The shipped service must keep the oversight-approved `feed --once --dry-run --live-facts` path and its shadow recording. See `deploy/systemd/pg-feeder.service:12` and `skills/plangraph-oversight/SKILL.md:63`.
- Remove `pg-land-train-tick` under D-7331, which records the December 18 retirement of alpha and landing trains. Remove both unit sources and the oversight timer expectation. The existing `Manifest::coverage` check rejects stale paths and must also reject the retired family if its old sources are reintroduced.

## State and ownership

The host release lock in `rust/plangraph-cli/src/host_sync_release.rs::install_with` serializes unit publication with binary installation. Validate the host role map and pinned unit plan before replacing binaries. Replace changed unit files atomically, then reload systemd and queue activation without blocking on units that can depend on host sync. The receipt records per-file installation and activation results. Older receipts load with an empty unit map. Reusing a verified binary release still reconciles units and the feeder hold.

Capture manifest-managed files and changes to systemd enablement and activity in the existing scheduled/manual refresh rollback journal before mutation. Preserve runtime enablement. When activation fails, restore the affected definitions and availability, including cancellation of queued starts. Reader rollback proves the old reader independently of the unit receipt. The owner hold and D-7331 retirement survive rollback. A failed direct install returns the unit and action and can retry from the committed sources.

## Call paths

`host-sync run`, `--refresh-main` and `--install-release` share `install_with` in `rust/plangraph-cli/src/host_sync_release.rs`. That path publishes unit rows with both compiled and transferred releases and refreshes them when reusing binaries. The dry run uses the candidate's pinned plan. `--check-release` exposes the resulting receipt. `deploy-status` confirms a held timer is disabled and inactive. Merge-close labels each held feeder pair and preserves pending evidence for other pairs on the same item. See `rust/plangraph-cli/src/merge_close.rs::ClosePass`.

## Reuse

Use the manifest role and enable-unit selection, the existing atomic copy and write functions, the host command runner, and `Snapshot` in `rust/plangraph-cli/src/host_sync_release/rollout_restore.rs`. Use the config directory resolver in `rust/worker-core/src/host_projection.rs` for the role file and registry. Share unit publication with the existing scheduled unit-file list for explicit copies from `deploy/systemd`. Record and verify these copies in the release receipt. Families shipped from other directories follow the manifest's role selection.

## Tests

- `release_installs_and_enables_a_missing_manifest_unit` drives the scheduled release and verifies committed bytes, enablement and activation receipt.
- `release_installs_a_held_feeder_without_enabling_it` drives the same release with the marker present and checks both installed files plus the owner-hold receipt. `read_live_reports_owner_hold_for_the_feeder` checks the deployment observation.
- `failed_release_restores_manifest_units_and_enablement` drives the health-failure rollback after unit activation.
- `deploy_manifest_rejects_reintroduced_landing_train_units` adds back a retired family and its file inventory and expects coverage to refuse it.
- The merge-close scan fixture checks a missing feeder requirement under a hold and a keeper-only controller's missing snapshot-pull requirement.
- Rollout tests check explicit copies, role-skipped families outside `deploy/systemd`, and explicit-file drift. Oversight tests cover registry fallback, XDG configuration, and refusal of a malformed registry before the heartbeat.

## Non-goals

Privileged units and rendered unit families keep their existing provisioning paths. Operator approval, push, review seats and live rollout are outside this batch. Python remains frozen under D-7207.

## Acceptance

Run the card's targeted Rust tests, the touched crate's tests and clippy with warnings denied, formatting, commit gate, changelog/docs check and scrub. Record the per-host rollout evidence on the item after authorization.

## D-7347 rollout incidents

Validate the complete pinned unit plan before checkout advance, hooks or
binary publication. Refuse a candidate with unresolved roles and report the
affected families together. Missing site inputs withhold the affected families
from activation and name each missing file or setting in the release receipt.
The rest of the release still installs. A later cycle can reconcile a withheld
family on the same release once its inputs are available. The snapshot family
includes the pull and the failure-health service.
The production checkout alarm requires its site-provided alert command, and
the Omnigraph snapshot timer ships with the same release as its supporting CLI.

Replace a unit's checkout symlink with the committed copy and capture the old
link in the rollback journal. An operator-disabled timer holds its family.
A masked timer, including a template timer, prevents writes to all its family
members. The receipt retains explicit copy requests withheld by a mask. Host
sync suspends persistent and runtime links in their original scopes and records
the timer's disposition when a marker is lifted.
The `merge-close.off` marker holds both merge-close timers. A first scheduled
Keeper merge-close pass initializes its cursor from recorded merge evidence
and includes older pending work. Repositories that fail pinning or warming
stay eligible for bootstrap until a later pass evaluates them.

Compare failed units against the activities and journal results observed before
publication. First-start failures leave the installed release in service. A
confirmed regression attributes the revert to the GitHub PR owning the
first-parent landing whose diff changed the failing unit's manifest row or
unit file since the last receipted release. Conflicting, missing, or mixed
failure attribution withholds the revert.

D-7396 defines the [rerun evidence required to confirm a scheduled rollout
regression](LE-HOST-SYNC-ROLLBACK-ON-TRANSIENT-UNIT-FAILURE.md#decision-sources).
The owning-landing rules above apply after that confirmation.
