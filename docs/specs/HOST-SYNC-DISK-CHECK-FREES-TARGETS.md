# Recheck release disk admission after reclaiming finished targets

plan_source: batch b4r-1093, operator order 2026-12-20, D-7318 and D-7336
base commit: a1261dee0b455560305f7285e19146c4c019211d
card SHA-256: e53957a1cc02346b64b076b35bf10f3051469b048fb7a1154929580edb6978c1
tree SHA-256: 15835a83359f5da8cf08231945e82259dbaef18e8c9e5e63f9cf8c269e8cd06b
evidence_after_deploy: Observe a pressured host-sync cycle reporting its reclamation and second mount sample without depending on the installed disk-hygiene binary.

## Objective

Give a local release build one bounded cache reclamation pass before refusing it for low disk space. The D-7318 response recovered 96 GB by hand because the existing hygiene executable could not run (plangraph:HOST-CODE-SYNC).

## Decision sources

- The common release build path retries the same Cargo placement admission when it reports that no configured mount meets the floor or that the pinned build mount is below the floor. Other admission errors propagate. Check-only previews use their non-mutating placement check. [rust/plangraph-cli/src/host_sync_release/build.rs::target; rust/plangraph-cli/src/host_sync_release/rollout_preview.rs::local_build_target; rust/worker-core/src/cargo_build_target.rs::resolve_with_policy; rust/worker-core/src/work_disks.rs::select_with_policy]
- Reclaim only verified inactive run targets. A target needs terminal ownership from the existing run record or private Cargo pool ownership reader. Reuse the managed and state checkout layouts, the writer lock for in-checkout targets, and the Cargo lease where applicable. Keep targets with active or unknown owners, insufficient process evidence, live references, or protected contents. [rust/worker-core/src/disk_finished_runs.rs::checkout; rust/worker-core/src/disk_finished_runs.rs::owner; rust/worker-core/src/sweep_runs.rs::target_run_ownership; rust/worker-core/src/cargo_run_target.rs::run_targets; rust/worker-core/src/reaper/automatic.rs::Cleanup::target]

## State and ownership

One shared automatic cleanup lock serializes passes. Remove the private Cargo target's lease receipt with the cache while holding its lease. Run metadata, refs, logs and source trees remain available. Retry admission once even if cleanup reports a failure. A refusal combines current mount measurements with removed paths, estimated bytes and retained paths or the cleanup error. [rust/worker-core/src/reap_run_dirs.rs::lock_writer; rust/worker-core/src/cargo_run_target_sweep.rs::sweep_run_targets_under_pressure; rust/worker-core/src/work_disks.rs::select_with_policy]

## Call paths

The timed rollout and explicit release installer reach the wrapper through the shared local build path, including the candidate hook build. The pass inspects run worktrees and private run pools. [rust/plangraph-cli/src/host_sync_release.rs::install_with; rust/plangraph-cli/src/host_sync_release/claude_hooks.rs::install; rust/worker-core/src/reaper/finished_targets.rs::reap_run_targets]

## Reuse

Call the reaper in-process without requiring an installed disk-hygiene executable. Reuse run and pool lookup, the Cargo target markers and the guarded cache-removal path. [rust/worker-core/src/disk_finished_runs.rs::checkout; rust/worker-core/src/cargo_run_target.rs::run_targets; rust/worker-core/src/private_targets.rs::has_cache_tag; rust/worker-core/src/cargo_pool_trim.rs::remove_guarded_if]

## Tests

- `finished_run_targets_reap_only_verified_inactive_caches` drives shared run target cleanup against temporary terminal, active and protected records in worktrees and Cargo pools. The lease receipt persists for preserved caches and is removed with a reclaimed cache.
- `disk_admission` exercises the real release build's admission wrapper with controlled readings, including healthy, recoverable, still-low, cleanup error, and unrelated-refusal cases.
- `disk_admission_reclaims_a_full_mount_beside_an_unreadable_mount` verifies that a measured shortage still triggers reclamation when another mount is unreadable.

## Non-goals

Keep the configured disk floor, inherited pin semantics, read-only previews, and installed release activation rules. Live deployment is separate from this batch. [rust/worker-core/src/cargo_build_target.rs::resolve_child; rust/plangraph-cli/src/host_sync_release/rollout_preview.rs::local_build_target]

Later step under D-7336. Consider Cargo targets in hand-writer checkouts after the standalone reaper lands.

## Acceptance

Run the two card checks and confirm that a remaining refusal identifies observed disk space and the cleanup outcome. [rust/worker-core/src/work_disks.rs::select_with_policy]
