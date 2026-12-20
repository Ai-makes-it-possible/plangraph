# HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION

- plan_source: Keeper item `plangraph:HOST-PROFILES-DRIVES-ORDER-AND-TRAITS-IN-CONFIGURATION` (operator digest, router rule 3.117 (D-7081), and imported design at edc2dc7f7).
- base commit: `e75569ca3`.
- card SHA-256: `3b1b5fd9bed55d467f2c8553cd317e47a99065084478ecc38c65980ea52c894a`.
- tree SHA-256: `156fad5d04e44b668bf6de8ac67a12f3b5609beef6eb422c8482734e491ef6c1`.
- evidence_after_deploy: Capture the profile revision, generated installation and remote launch environment, selected build and worktree locations, and readiness observations on each enrolled host after activation. Record hardware claims only from measured host inventory.

## Objective

Make a validated host profile the source of drive policy, placement traits and capacity for each enrolled worker.

## Decision sources

- Rule 3.117 (D-7081, router/DECISIONS.md) gives configuration ownership to the profile. D-7124 temporarily stopped unrelated work and supplies no drive policy. D-7207 governs the Rust implementation. Enrollment uses the current registry identity. The tracked example and `HostProfile::path_in`, `validate`, `drives_for` and `env` already define the shape and wire encoding. Preserve that schema, including the four roles, drive floors, selection, pool slots, writer caps and traits (`configuration/hosts/example-host.toml`, `rust/worker-core/src/host_profile.rs::HostProfile`, `rust/worker-core/src/host_profile/environment.rs::env`).
- Generate the profile-managed portion of the existing host registry and its environment from validated profiles. Preserve routing, aliases, transport and repository fields from registry ownership. Resolve the local canonical ID once. Enrolled profiles use their writer cap even when hardware permits more. Hosts with absent profiles use legacy deployment inputs during enrollment and cannot satisfy an explicit trait requirement. A malformed or mismatched profile refuses activation (`rust/worker-core/src/hosts.rs::HostRegistry::validate`, `rust/plangraph-cli/src/feeder/capacity.rs`).
- Reuse native drive policy and its persisted cursor for build and worktree choices. For tmp and cache, select on first activation and each newly accepted profile generation with the canonical drive order and live floors. Add `HostProfile::env_with_role_cursors(home, cursors: &BTreeMap<DriveRole, u64>, free_gb)`; keep `env` and `env_file` as compatibility wrappers for existing scalar-cursor callers. The installer reserves the next cursor only for round-robin roles taken by the env projection (Build when it emits a build directory, Tmp and Cache), using `reserve_drive_cursor` under the projection lock in separate private files named `profile-cursor-ROLE` under per-host state. Build and worktree allocation keep their existing runtime cursors. The installer journals reserved cursors by candidate generation before publishing so a retry reuses them. An unchanged active generation or preview takes no reservation. A crash before a reservation is journaled may skip a turn; it cannot reuse another generation's published value. Provision the managed subdirectory under the selected eligible mount with the service identity before publishing. Root-only roles use the base's home/system default paths. Refuse activation when no declared drive is eligible or a selected directory cannot be used (`rust/worker-core/src/host_profile/drive_policy.rs::DrivePolicy`, `rust/worker-core/src/host_profile/environment.rs::env`, `rust/worker-core/src/work_disks.rs`).
- Use a `required_traits` object at native placement input with optional `arch` string, `gpu` boolean and `minimum_net_class` enum (`slow`, `fast`, in that ascending order). Omitted fields carry no requirement. An architecture string must exactly match the profile, and a supplied GPU boolean must match exactly. `fast` meets both network requirements, `slow` meets only `slow`, and absent or unrecognized profile net classes meet neither. The generated registry writes `hosts[].traits` with `arch`, `cpus`, `ram_gb`, `gpu`, `net` and `low_power` using the existing `Traits` shape. Add optional `HostEntry::traits` and `Candidate::traits`; `package_placement::load_for_role` copies this field from the matching registry entry, and session placement resolves that same canonical entry, including aliases. Update existing Rust candidate literals with absent traits where relevant. Derive traits only from the validated profile, never from free CPU, RAM or disk observations. Among eligible candidates prefer non-low-power workers, then apply the existing fallback, resource and stable tie order. Resource floors, reachability and caps remain hard admission checks. Omitted or unknown measurements cannot satisfy positive requirements (`rust/worker-core/src/host_profile.rs::Traits`, `rust/worker-core/src/package_placement.rs::ranked`, `rust/pg-spawnd/src/session/placement.rs::Placement`).

## State and ownership

The host installer owns generated registry/profile fields and environment. Stage and validate all projections before publication. Publish complete files atomically under the local sync lock and retain the previous generation on a failed refresh. Bind generated files to the checked-out profile revision, and require matching revisions at consumers that read both. Readiness names missing mounts, low space and missing, stale or conflicting projected settings without making repairs. Collect actual fleet profiles from authorized measured inputs at enrollment, outside public source (`rust/plangraph-cli/src/host_sync_release/projections.rs::refresh`, `rust/worker-core/src/host_profile/drive_drift.rs::drift`).

## Call paths

Ordinary sync before its tools-present early return and both release projections use one generator. Route the generated settings through the existing registry env and unit projection, including the feeder and watchdog. Native auto placement, named local and remote/forwarded placements validate the same traits and consume target-side settings. Check identity and revision at the receiving end before reserving a drive. Refuse enrollment while any enabled local or remote Python placement path can select the worker, including explicit aliases and queued retries. Before publishing a profile, require the coordinator's deployment readback enumerating active launcher routes and canonical destination IDs at the same registry revision. Accept only if every route to the worker executes the native trait gate. Missing inventory, a changed route revision or a legacy route leaves the worker unenrolled. Keep the legacy registry and service entries until the approved route cutover supplies that proof. Check the readback again on reactivation and before admitting profiled placement. Readiness reads the same profile in local and remote probe contexts (`rust/plangraph-cli/src/host_sync.rs`, `rust/plangraph-cli/src/host_sync_release/projections.rs::refresh`, `rust/pg-spawnd/src/session/remote.rs::send`, `rust/plangraph-cli/src/site/host_run.rs::run`, `rust/worker-core/src/bin/pg-host-readiness.rs`).

## Reuse

Use `HostRegistry::resolve`, `HostProfile::env_file`, `HostProfile::pick`, `reserve_drive_cursor`, worktree and build resolution and the existing capacity clamp. Keep transport inventory independent from per-host policy. `rust/worker-core/src/host_profile/drive_policy.rs`, `rust/worker-core/src/cargo_build_target.rs`, `rust/plangraph-cli/src/feeder/capacity.rs`.

## Tests

- `profile_enrollment_refreshes_ordinary_fresh_and_same_release` drives all installer entries with two eligible drives, a root-only host, a wrong identity, and a projection write failure. Assert previous generation remains usable, tmp and cache are writable, their cursors advance independently across accepted generations, unchanged refresh does not advance either cursor, and the feeder observes the configured cap. A missing route readback and an enabled legacy route each prevent enrollment.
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

## Review r1 muse

PATH. The spec now binds typed requirements and network ordering to generated registry traits, names the candidate source, and makes remaining Python placement a refusal at enrollment. STATE. Role-keyed projection cursors preserve the scalar API and define retry and publication. SCOPE. The schema example stays in the read set.
