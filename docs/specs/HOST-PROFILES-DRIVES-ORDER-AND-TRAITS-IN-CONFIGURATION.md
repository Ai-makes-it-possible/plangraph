# HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION

- plan_source: Keeper item `plangraph:HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION` (operator digest, router rule 3.117 (D-7081), and imported design at edc2dc7f7).
- base commit: `e75569ca3`.
- card SHA-256: `0897ca26900a1c0141c2deb658f85889335534ed2e84471c37c0b0639795af1d`.
- tree SHA-256: `1e58cd3c928762490ee2f705fb50189cd0081dccd2919ba4acf86a3865ca27e1`.
- evidence_after_deploy: Capture the profile revision, generated installation and remote launch environment, selected build and worktree locations, and readiness observations on each enrolled host after activation. Record hardware claims only from measured host inventory.

## Objective

Make a validated host profile the source of drive policy, placement traits and capacity for each enrolled worker.

## Decision sources

- Rule 3.117 (D-7081, router/DECISIONS.md) gives configuration ownership to the profile. D-7124 temporarily stopped unrelated work and supplies no drive policy. D-7207 governs the Rust implementation. Enrollment uses the current registry identity. The tracked example and `HostProfile::path_in`, `validate`, `drives_for` and `env` already define the shape and wire encoding. Preserve that schema, including the four roles, drive floors, selection, pool slots, writer caps and traits (`configuration/hosts/example-host.toml`, `rust/worker-core/src/host_profile.rs::HostProfile`, `rust/worker-core/src/host_profile/environment.rs::env`).
- Generate the profile-managed portion of the existing host registry and its environment from validated profiles. Preserve routing, aliases, transport and repository fields from registry ownership. Resolve the local canonical ID once. Enrolled profiles use their writer cap even when hardware permits more. Hosts with absent profiles use legacy deployment inputs during enrollment and cannot satisfy an explicit trait requirement. A malformed or mismatched profile refuses activation (`rust/worker-core/src/hosts.rs::HostRegistry::validate`, `rust/plangraph-cli/src/feeder/capacity.rs`).
- Reuse native drive policy and its persisted cursor for build and worktree choices. For tmp and cache, select at environment refresh with the same canonical drive order, live floors and role-specific cursor. Provision the managed subdirectory under the selected eligible mount with the service identity before publishing. Root-only roles use the base's home/system default paths. Refuse activation when no declared drive is eligible or a selected directory cannot be used (`rust/worker-core/src/host_profile/drive_policy.rs::DrivePolicy`, `rust/worker-core/src/host_profile/environment.rs::env`, `rust/worker-core/src/work_disks.rs`).
- Add typed required traits at native placement input. Recognize arch, GPU availability and a minimum network rate using the profile fields. All requirements must match. Among eligible candidates prefer non-low-power workers, then apply the existing fallback, resource and stable tie order. Resource floors, reachability and caps remain hard admission checks. Omitted or unknown measurements cannot satisfy positive requirements (`rust/worker-core/src/host_profile.rs::Traits`, `rust/worker-core/src/package_placement.rs::ranked`, `rust/pg-spawnd/src/session/placement.rs::Placement`).

## State and ownership

The host installer owns generated registry/profile fields and environment. Stage and validate all projections before publication. Publish complete files atomically under the local sync lock and retain the previous generation on a failed refresh. Bind generated files to the checked-out profile revision, and require matching revisions at consumers that read both. Readiness names missing mounts, low space and missing, stale or conflicting projected settings without making repairs. Collect actual fleet profiles from authorized measured inputs at enrollment, outside public source (`rust/plangraph-cli/src/host_sync_release/projections.rs::refresh`, `rust/worker-core/src/host_profile/drive_drift.rs::drift`).

## Call paths

Ordinary sync before its tools-present early return and both release projections use one generator. Route the generated settings through the existing registry env and unit projection, including the feeder and watchdog. Native auto placement, named local and remote/forwarded placements validate the same traits and consume target-side settings. Check identity and revision at the receiving end before reserving a drive. Use the deployed native Rust entry path for profile-enrolled placements and keep the legacy Python paths frozen. If an old launcher can bypass that route, migrate it under the native spawner cutover before enrolling that host. Readiness reads the same profile in local and remote probe contexts (`rust/plangraph-cli/src/host_sync.rs`, `rust/plangraph-cli/src/host_sync_release/projections.rs::refresh`, `rust/pg-spawnd/src/session/remote.rs::send`, `rust/plangraph-cli/src/site/host_run.rs::run`, `rust/worker-core/src/bin/pg-host-readiness.rs`).

## Reuse

Use `HostRegistry::resolve`, `HostProfile::env_file`, `HostProfile::pick`, `reserve_drive_cursor`, worktree and build resolution and the existing capacity clamp. Keep transport inventory independent from per-host policy. `rust/worker-core/src/host_profile/drive_policy.rs`, `rust/worker-core/src/cargo_build_target.rs`, `rust/plangraph-cli/src/feeder/capacity.rs`.

## Tests

- `profile_enrollment_refreshes_ordinary_fresh_and_same_release` drives all installer entries with two eligible drives, a root-only host, a wrong identity, and a projection write failure. Assert previous generation remains usable, tmp and cache are writable, and the feeder observes the configured cap.
- `profile_traits_apply_to_local_compare_retry_and_forward` drives native placement with a missing local GPU, equally healthy remote workers, an alias and a forwarded request. Assert local comparison and retry refuse even with zero remote candidates. Assert the received probe/launch settings and a successful root-only launch under the default worktree root.
- `profile_readiness_names_floor_and_projection_drift` drives readiness JSON through an absent mount, insufficient space and mismatched env. Existing drive-policy tests continue to cover ordered and round-robin build and worktree placement.

## Non-goals

Live enrollment, private inventory publication, new hardware limits, rewriting transport configuration and moving Windows filesystems.

## Acceptance

Run both card test commands. Enrollment evidence must demonstrate refusal before installing an invalid profile and positive placement with the enrolled one.

## Imported design review notes

Source `edc2dc7f7` on `lane/specs-claimed-p10-d2`. Round one corrected the registry citation, release hook, writer cap, resolver and floor parsing, additional local paths and file budgets. Round two returned DESIGN-CHANGE. It found that ordinary overflow ties are alphabetical, remote-first ties follow configured order and an equal local comparison favors local. It also corrected the historical file-size citation from the documentation headroom to the code cap. The reviewer verified the former card and tree pairing and digests. D-7207 replaces the proposed Python changes.

- D2, blocking. The unset-list selector check could pass without launching. Verify native admission uses the default run directory with generated root-only settings.
- D8, blocking. Ordinary sync has a tools-present early return and a different private checkout lookup. Resolve the Plangraph checkout before that branch and cover ordinary, fresh-release and same-release projection.
- D9, blocking. Unit-only env loading misses SSH and WSL launches and probes. Assert the settings received at the destination, including the order of operator overrides.
- D10, blocking. The former schema exposed tmp and cache rules without defining their consumers, and the TMPDIR could be absent. Verify provisioning and writable selected directories for worktree and tmp and test cache projection as well.
- D5, blocking. Resolve local and remote aliases to the registry ID. The local compare path must refuse missing traits when the candidate list is empty, as must the ordinary shortcut and retry.
