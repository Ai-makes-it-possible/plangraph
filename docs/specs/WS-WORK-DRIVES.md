# WS-WORK-DRIVES

plan_source: Supplied WS-WORK-DRIVES digest and D-6580, D-6583, D-6612, D-6649. See the separate WS-WORK-DRIVES-BUILD-POOL design.
base commit: 00bd13543
card SHA-256: 4abe754267f46f669d6a7ee634bbccbc6565fdeebe7a91f49d411d5a65f92e0d
tree SHA-256: 279e060e1351495494ada64fbd3427c03eb81fe596819ae5bd1817f9fc69eb3a
evidence_after_deploy: Capture before and after root usage, installed profile and mount identity, cleanup log with bytes freed and 15 parallel writer build receipts showing real work and build paths.

## Objective

Activate the existing WSL work-disk policy on the workstation and verify that new work and timed cleanup keep the root filesystem below the required watermark.

## Decision sources

The supplied digest authorizes the designated D drive for build/cache and F drive for Git work, G for copies that can be regenerated, and H only on specific owner approval. Keep ext4 inside WSL, compare filesystem identity and permissions after mount, and keep sole unpublished work on an approved primary. The profile design owns ordering and floor shape. The later WS-WORK-DRIVES-BUILD-POOL spec controls build selection and sticky targets. The work-root item controls creator convergence and does not displace workstation role restrictions.

## State and ownership

The workstation host session owns private profile and mount changes. Inventory and run the installed cleanup in report mode before authorized deletion. Keep mount definitions persistent across WSL restart and verify both devices after restarting. If a work disk vanishes or both miss their floor, refuse new placement and record a named reason. Keep the existing interval and alert plumbing unless live evidence identifies a gap.

## Call paths

E1 enrolls and verifies host profile, build-target preview and effective work-root location. E2 uses the existing hygiene timer and journal. E3 uses newly admitted writer runs and checks real filesystem identities and refusal evidence. No mount or workload operation occurs during the spec batch.

## Reuse

Use public rust/worker-core/src/work_disks.rs::worktree_disk and rust/worker-core/src/cargo_build_target.rs::preview_child through the deployed CLI tools. Reuse the existing WSL cache guard, profile drift check and disk-hygiene units.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `docs/operations/spawner-disk-admission.md` | changed | `profile_and_mount_live_probe` | See probe steps below. |
| X2 | E2 E3 | B2 | `docs/operations/spawner-disk-admission.md` | changed | `timer_and_parallel_admission_probe` | See probe steps below. |

X1 / E1 / B1 is the profile-and-mount live probe in docs/operations/spawner-disk-admission.md. Check each approved role, device and mount before and after a WSL restart and record that unpublished work is ineligible for the cache-only drive. X2 / E2 E3 / B2 is the same runbook's timer and parallel-admission probe. Capture cleanup bytes, root use under 80 percent, a named all-disk floor refusal and 15 actual concurrent writers with zero disk refusals. These are named operational probes with rows in the tree.

## Non-goals

Dell disk setup and coding host capacity remain their own items. The public runbook uses placeholders for host-local paths and identities.

## Acceptance

Run the card's existing worker floor fixture, then execute both named runbook probes on the workstation. A build path prediction without matching run receipts does not satisfy the parallel trial.

```sh
cargo test --offline --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test work_disks
```

## Open questions

- Q1. Does the later multi-drive placement order supersede D/F role separation for this host? Options: keep fixed roles with G cache-only, or use widest eligible pools with a prohibition on sole copies on G. Default: keep fixed roles until the owner confirms a revised assignment.
