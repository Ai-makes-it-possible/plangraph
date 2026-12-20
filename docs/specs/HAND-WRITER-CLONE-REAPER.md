# Reap finished hand-writer clones

plan_source: batch b4r-1093, operator order 2026-12-20 and D-7318
base commit: a1261dee0b455560305f7285e19146c4c019211d
card SHA-256: c968ce4d16cad42d243d6f5480fae0eddb40d742bab6ba8be088bfed3b6c8067
tree SHA-256: d2524c7d36dd7c35954ffd0ff0311fd2fe597186b66cc61c473d014843921a0c
evidence_after_deploy: Verify a journal summary on each configured Linux host and compare work-mount free bytes before and after the timer.

## Objective

Automatically reclaim finished hand-writer checkouts from configured host roots. The D-7318 incident recorded 82 clones consuming about 1.4 TB, a 9.76% free-space refusal and 96 GB recovered by hand (plangraph:HOST-CODE-SYNC).

## Decision sources

- The timer and host-sync read the same optional systemd environment file, with a path list in `PLANGRAPH_HAND_WRITER_ROOTS` using the platform separator already used for mount lists. Only direct descendants of canonical absolute roots are candidates. Reject symlinks, mount crossings and non-clones. [deploy/systemd/pg-worktree-sweep.service:5–6; rust/worker-core/src/work_disks.rs::configured_list; rust/worker-core/src/reap_journal.rs::check_mounts_below]
- Read the symbolic branch and the origin repository's same-repository pull rows. An open pull wins over any closed row. A completed pull is MERGED or CLOSED. Missing, truncated or unavailable evidence keeps the clone. Confirm that HEAD and local branch and tag refs are contained by currently advertised origin refs that can be resolved locally. [rust/worker-core/src/sweep_facts.rs::pull_inventory; rust/worker-core/src/work_copies/reap.rs::source_retains_refs]
- Check source status including ignored and untracked files after cache cleanup. Standard target directories are eligible independently of working changes or publication only when marked by a valid Cargo cache tag and Git proves their contents ignored and untracked. [rust/worker-core/src/sweep_facts.rs::clean_status; rust/worker-core/src/main_target.rs::ignored_rust_target; rust/worker-core/src/shared_target.rs::CACHEDIR_SIGNATURE]
- Apply the site protection policy, explicitly keep any path containing the protected project substring, and refuse protected entries and nested repositories underneath a recursive removal. Load pin, live-run and unit references and refresh the existing process inventory at removal, including cwd, open descriptors and explicitly assigned Cargo targets. Missing evidence keeps the candidate. [rust/worker-core/src/cleanup_policy.rs::Policy; rust/worker-core/src/disk_hygiene.rs::Guards; rust/worker-core/src/disk_runtime_inventory.rs::hygiene_references; rust/worker-core/src/reap_run_dirs.rs::reject_nested_checkouts]

## State and ownership

Use one nonblocking state lock across automatic passes and the existing Cargo target lease during target inspection and removal. Recheck directory identity and the authorization just before unlink and journal through the existing cleanup journal. Interrupted or refused paths remain subject to the next scan. Report removed paths, kept paths and reasons, and estimated bytes reclaimed in one JSON line. [rust/worker-core/src/cargo_cache.rs::try_exclusive_lease; rust/worker-core/src/cargo_pool_trim.rs::remove_guarded_if; rust/worker-core/src/cleanup_policy.rs::remove]

## Call paths

The tracked timer invokes a new explicit automatic mode of `pg-worktree-sweep` using a service pre-start command. The automatic implementation exposes a targets-only mode for the dependent item. [deploy/systemd/pg-worktree-sweep.service:5–6; rust/worker-core/src/bin/pg-worktree-sweep.rs::run]

## Reuse

Extend the sweep's GitHub pull reader and use the existing protected-path, checkout status, process, lock and journal mechanisms for both modes. [rust/worker-core/src/reaper.rs::run; rust/worker-core/src/sweep_facts.rs::pull_inventory; rust/worker-core/src/cargo_pool_trim.rs::remove_guarded_if]

## Tests

- `hand_writer_reaps_finished_clones_and_preserves_source_with_work` drives the shared pass with local Git remotes and controlled pull/process evidence. It checks merged, closed, open, dirty, unpushed and remote-ref removal cases, plus separately reclaimable and tracked targets.
- `hand_writer_preserves_active_and_protected_paths` exercises process references, incomplete authority, protected descendant names and symlink boundaries.
- `hand_writer_targets_only_keeps_source` exercises the entry point shared with host-sync.

## Non-goals

The existing approval-based linked-worktree, quarantine and remote-branch workflows retain their scope. Deployment and changes to untracked host-local scripts require host access. [rust/worker-core/src/reaper.rs::run; deploy/systemd/pg-worktree-sweep.timer:1–8]

## Acceptance

Run the card check and verify the Rust fixture summaries and kept-path reasons. The deploy observation uses the existing timer journal. [deploy/systemd/pg-worktree-sweep.timer:4–6]
