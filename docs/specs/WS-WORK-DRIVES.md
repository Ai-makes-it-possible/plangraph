# WS-WORK-DRIVES

plan_source: Supplied WS-WORK-DRIVES digest and D-6580, D-6583, D-6612, D-6649. See the separate WS-WORK-DRIVES-BUILD-POOL design.
base commit: 00bd13543
card SHA-256: 926fd8033dc475b77e0243a8569b554e2f258d2cc768f88e8ba87683ccab5bf1
tree SHA-256: 287a230c1d8ee17eafee7966e6e949aafbd655961ae1a2ef915fd9021ec354bd
evidence_after_deploy: Capture before and after root usage, installed profile and mount identity, cleanup log with bytes freed and 15 parallel writer build receipts showing real work and build paths.

## Objective

Activate the existing WSL work-disk policy on the workstation and verify that new work and timed cleanup keep the root filesystem below the required watermark.

## Decision sources

The existing Workstation work drives section in docs/operations/worker-disks.md:40–66 owns the rollout, and docs/operations/spawner-disk-admission.md:48–63 owns the per-worker evidence steps. D-6580, D-6583, D-6612, D-6649 and the supplied digest set this rollout's policy. Use D for build/cache and F for worktree. Express G's restriction to regenerable data through the profile: it may have cache or build roles, and must have no worktree role. H is generally approved by the existing guide, but stays outside this activation until the owner gives the specific go-ahead required by the digest. Record both facts in the primary runbook. The prior rollout changelog at changelog.d/WS-WORK-DRIVES.md:1–4 covers four drives. The build-pool design owns most-free eligible mount selection and per-run stickiness. Worktree creator convergence stays with WORKTREES-ONE-ROOT-PER-HOST. Profile roles and capacities come from configuration/hosts/example-host.toml:7–8 and :18–40.

## State and ownership

The workstation owner applies private profile and persistent mount definitions. Record WSL root use and inspect the existing cleanup dry-run before any approved apply. D and F are mandatory for this rollout. Compare the registered backing drive, ext4 filesystem identity and fixed mount before and after a WSL restart. G is optional and H requires explicit activation. Fail X1 if either mandatory mount is absent, aliased, non-ext4 or uses the wrong effective role. Simulate low space through fixture observations at the existing floor boundary. Require no checkout creation when every worktree-role mount fails and require the existing disk_low reason containing no work mount satisfies generated worktree policy from rust/worker-core/src/work_disks.rs:102–113.

## Call paths

E1 extends the existing steps in docs/operations/worker-disks.md:40–66. Cross-reference the build preview and placement samples in docs/operations/spawner-disk-admission.md:48–63 and the profile schema. E2 uses the disk-hygiene user timer and the cleanup and capacity report described in docs/operations/worker-disks.md:68–82. E3 uses actual writer receipts and their simultaneous active build intervals. The proof runs as an authorized host rollout.

## Reuse

Use rust/worker-core/src/work_disks.rs::worktree_disk, rust/worker-core/src/cargo_build_target.rs::preview_child and rust/worker-core/src/host_profile/drive_drift.rs::drift through the deployed commands. The WSL cache guard is described in docs/operations/worker-disks.md:116–124. Use deploy/systemd/pg-disk-hygiene.timer and deploy/systemd/pg-disk-hygiene.service with report and journal readback. Reference docs/operations/spawner-disk-admission.md from the primary runbook. This avoids reopening the historical 221-line budget in the build-pool design.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 | B1 | `docs/operations/worker-disks.md` | changed | `profile_and_mount_live_probe` | D and F each retain their ext4 identity and fixed mount across restart. Effective build/cache resolve to D and worktree resolves to F. G has no worktree role and H is absent unless explicitly authorized. |
| X2 | E2 E3 | B2 | `docs/operations/worker-disks.md` | changed | `timer_and_parallel_admission_probe` | A completed timer invocation frees positive bytes. Root ends below the 75 percent alarm with at least 5 GiB free. An all-worktree-disk floor failure refuses before checkout creation. Fifteen distinct actual writers overlap in their build intervals with valid D/F placement and zero disk refusals. |

1. X1 records before and after mount IDs, filesystem types and mount paths from the effective profile and OS mount inventory. Assert the mandatory D/F identities are distinct and match their Windows backing assignments. Verify the drift check passes. Inspect the effective worktree mount list and prove it excludes G. Match admitted build and worktree paths to the D/F devices.
2. X2 records the timer invocation, cleanup report and root disk observations. The original digest requires under 80 percent used. This probe additionally requires no 75 percent alarm and at least 5 GiB free. Those are distinct from the 80 percent cleanup trigger and the watchdog in docs/operations/spawner-disk-admission.md:152–153 and docs/operations/worker-disks.md:107–114. Simulate the all-disk floor failure without filling a disk. Verify effective max_writers and pool_slots are each at least 15 under an owner-approved trial configuration. A capacity refusal or smaller overlap marks the trial incomplete, even with zero disk refusals. Keep infrastructure and capacity refusals distinct from disk refusals.

## Non-goals

Dell disk setup and coding host capacity remain their own items. The public runbook uses placeholders for host-local paths and identities.

## Acceptance

Add both named probe sections as level-three headings in the existing worker-disks runbook. The authorized host operator supplies a version 1 WORK_DRIVE_PROOF JSON receipt from the named live probes. Record the X1 mount identities, ext4 type, fixed paths and effective role booleans, the G worktree exclusion and H authorization or non-use. Record X2's timer evidence, root measurement, simulated floor refusal and all 15 actual concurrent successful writer build intervals. Bind run mount labels to the devices inspected in X1. An absent receipt, malformed probe result or missing headings fails the card command. Private evidence stays outside the repository.

```sh
test -s "$WORK_DRIVE_PROOF" && rg -q '^### profile_and_mount_live_probe$' docs/operations/worker-disks.md && rg -q '^### timer_and_parallel_admission_probe$' docs/operations/worker-disks.md && jq -e 'def disk: .type == "ext4" and (.before_id | length) > 0 and .before_id == .after_id and (.before_mount | length) > 0 and .before_mount == .after_mount; .version == 1 and (.x1.d | disk and .build and .cache and .worktree == false) and (.x1.f | disk and .worktree and .build == false) and .x1.d.after_id != .x1.f.after_id and .x1.g_worktree == false and (.x1.h_active == false or .x1.h_approved == true) and .x1.drift_clear == true and .x2.cleanup_bytes > 0 and (.x2.root_used_pct | type) == "number" and .x2.root_used_pct >= 0 and .x2.root_used_pct < 75 and (.x2.root_free_bytes | type) == "number" and .x2.root_free_bytes >= 5368709120 and .x2.floor_refused == true and .x2.floor_created == 0 and (.x2.floor_reason | startswith("disk_low: no work mount satisfies generated worktree policy")) and (.x2.max_writers | type) == "number" and .x2.max_writers >= 15 and (.x2.pool_slots | type) == "number" and .x2.pool_slots >= 15 and .x2.disk_refusals == 0 and (.x2.runs | length == 15 and (map(.id) | unique | length == 15) and all(.[]; (.id|type) == "string" and (.id|length)>0 and .worktree == "F" and .build == "D" and .exit == 0 and (.start|type) == "number" and (.end|type) == "number") and (map(.start)|max) < (map(.end)|min))' "$WORK_DRIVE_PROOF" >/dev/null
```

## Open questions

- Q1. Should a later owner-approved profile change the D/F roles or activate H? Options: keep the current rollout roles, or amend the primary runbook and proof expectations under an explicit new decision. Default: keep D/F roles and restrict G and H as above.
