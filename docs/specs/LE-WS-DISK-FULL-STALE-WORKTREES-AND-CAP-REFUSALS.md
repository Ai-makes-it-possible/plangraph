# LE-WS-DISK-FULL-STALE-WORKTREES-AND-CAP-REFUSALS

- plan_source. Keeper item `plangraph:LE-WS-DISK-FULL-STALE-WORKTREES-AND-CAP-REFUSALS`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `162293b132a9109fe4d8e8caebebdec30dcff40245257762f8e03ce3d4f2981f`.
- tree SHA-256. `ee4d311d2cf15c3216ab6225f6493c669ebc2dcebeea6d53560d04703c2f6b54`.
- evidence_after_deploy. Record one report/apply comparison on an approved host, disk and pool readings before/after, expected keep reasons, and an observed admitted and cap-refused run.

## Objective

Close the remaining disk-admission and reporting gaps without deleting active or unproved worktrees.

## Decision sources

- D-6767 records recurrence. D-6697 (router/docs/decisions-log.md:541 in the pinned routing checkout) approves only the incident's verified clean pushed removals and supplies the recovery proof rule. D-6887 (same ledger, :351) records the ordered replan: stale fast-check caches, approved job reaping, safe Cargo trimming, cap and refusal status, then live verification. Reuse any released slices already present and complete only the missing paths.
- At base, disk discovery starts from registered worktrees and bounded target scanning (rust/worker-core/src/disk_hygiene_plan_discovery.rs:128, :253–290 and :319–339). Derive legacy fast-check candidates from the configured agent cache boundary and validated `fc-*` target shape, never from an arbitrary writable path. Enumerate out-of-root job trees from Git's registered worktree inventory and authorized job roots. Require an exact current upstream branch head as backup, a clean checkout including untracked/ignored files, inactivity, agent ownership, registered job identity and all existing keep protections. A stale local remote-tracking ref alone is insufficient.
- Rust native launch already writes a refusal record with a nonzero inner exit for Cargo admission (rust/pg-spawnd/src/native_writer_commands.rs::execute). The legacy CLI has a typed formatter (src/plangraph/spawner/cli.py::_status_line). Ensure native dispatch consumes the durable status rather than assuming the outer process succeeding means the job completed.

## State and ownership

Disk hygiene owns discovery and reports; the existing approved worktree reaper owns removal. Do an exact per-candidate recheck immediately before apply, under existing ownership, mount and process protections. Hold or report when any proof is missing, the root is foreign, a symlink or mount boundary changed, or the job acquired a pin or lease. Remove registered jobs through the existing Git worktree operation with an exact authorized apply and preserved branch. The Cargo lease owner excludes live variants. Trim only idle variants inside the affected device and remaining admission budget; remeasure before refusing or reserving. The native worker publishes one terminal record with reason and numeric exit. Callers can replay it by run ID after transport loss without counting a second failure.

## Call paths

Extend `pg-disk-hygiene` discovery and report, hand eligible registered job trees to the approved reaper, and apply bounded trim in the normal and saved-run native Cargo admission path at rust/worker-core/src/cargo_build_profile.rs::resolve_native. Emit the status and alert through native spawn/placement and preserve it when forwarding. Use a distinct refused outcome for cap failure, failed for a worker/transport failure and completed only for actual completion. Missing or malformed terminal records fail the launch/reporting boundary. Leave the existing Python formatter untouched.

## Reuse

Use disk_hygiene_plan_discovery.rs::Layout, its FinalProof, the reaper's existing approved operation, cargo_pool_trim.rs::enforce_pool_cap and durable run lifecycle publication. Keep the existing lock, target floor and refusal deadline. Do not tune the cap to conceal cleanup or reporting errors.

## Tests

- `disk_hygiene_discovers_stale_fast_check_targets_in_configured_cache` distinguishes a proved legacy cache from live, unmarked or symlinked directories.
- `reaper_handles_only_approved_clean_remote_backed_job_trees` covers clean exact-remote, remote-moved, dirty, locked, pinned and unrelated out-of-root candidates. Exercise report mode and an interrupted apply.
- `cargo_cap_trims_idle_variants_before_refusal` proves admission after enough safe reclaim and a typed refusal when protected/active data keeps usage high. Retry cannot touch a leased target.
- `native_launch_logs_cap_refusal_from_durable_record` drives local and forwarded launch with the outer process returning success and inner status refused. Assert reason, alert, nonzero terminal result and separate completed/failed outcomes.

## Non-goals

General deletion approval, moving personal worktrees, raising the Cargo cap or broad live rollout are outside scope.

## Acceptance

Run the card targets. Compare report and approved apply on the incident class and read back an actual native refusal and clean subsequent admission. Record the D-6887 slice dispositions in the keeper item.
