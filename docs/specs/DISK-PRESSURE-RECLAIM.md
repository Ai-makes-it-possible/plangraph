# Reclaim idle Cargo output on the filesystem below its floor

plan_source — Supplied DISK-PRESSURE-RECLAIM item contract for sb10-1102, ordered on 21 December 2026. D-6826 and D-6887.

base commit — `38e38aaee`

card SHA-256 — `e74c17c46626c596d0448deab9ac9efaac6885e396a94eab69bb86bd383818e7`

tree SHA-256 — `6cf6bbd108d37e49429cbb77d463bd6b5738bf0ab7ebb92a0dcaef187b32f16b`

evidence_after_deploy — Deploy the disk hygiene binary through its existing manifest. Record per-filesystem before and after readings, skipped mounts and retained live artifacts during a bounded test pass.

## Objective

Reclaim idle Cargo artifacts within each pressured filesystem using fresh measurements and guarded deletion.

## Decision sources

Build from the existing device-scoped pressure pass in `rust/worker-core/src/disk_hygiene_plan.rs::reclaim_with_final_protection`, landed before this brief. It ranks candidates and tracks each device, but its immediate space sample occurs only on a success return. Apply must remeasure the same device after an attempted mutation, including a partially successful deletion reported as an error. Initial enumeration and rank are advisory. Use the device of the canonical candidate and a surviving probe location verified on that device. Keep equivalent dry-run projections separate from observed free space.

## State and ownership

Group by actual device and keep one start/end/result row per device. Acquire the existing exclusive target lease before the final proof. Recheck containment, Cargo markers, tracked files, process references, pins, runs and mount inventory while holding that lease. Refresh the mount guard immediately before mutation after the slow protection callback. A mount at the root or below it blocks deletion even on the same device. A mount can still contribute a measured report row. If the device probe disappears after an attempt, mark that device unavailable and skip subsequent attempts on it. Continue independently on other measured devices. A below-floor device retains its own stall evidence even when another device freed bytes.

## Call paths

- E1. Disk hygiene pressure pass. Extend `rust/worker-core/src/bin/pg-disk-hygiene.rs::execute_with` through `rust/worker-core/src/disk_hygiene_plan.rs::reclaim_with_final_protection`. Largest eligible artifacts get first opportunity on their own devices under existing budgets.
- E2. Locked removal and mount proof. Use `rust/worker-core/src/disk_hygiene_plan_discovery.rs::FinalProof::begin` and `rust/worker-core/src/disk_hygiene_plan_discovery.rs::FinalProof::remove`. Strengthen the shared `rust/worker-core/src/cargo_pool_trim.rs::remove_guarded_if` boundary after its final callback.

## Reuse

Use `rust/worker-core/src/cargo_pool_trim.rs::mount_guard`, existing reclaim ranking, device rows, and the per-device `rust/worker-core/src/disk_hygiene_plan.rs::HygieneReport::pressure_events`. The production chain is `rust/worker-core/src/reap_journal.rs::check_mounts_below` calling `rust/worker-core/src/reap_journal.rs::mount_points`. Extend the existing `rust/worker-core/src/reap_journal.rs::with_inventory` fixture there to install a thread-local provider that can return different inventories on successive reads and restores the previous provider on scope exit, including panic or nested use. Preserve the existing static fixture entry for library callers. Add a doc-hidden re-export in `rust/worker-core/src/lib.rs` for Linux debug builds with `test-support`, so the bin exercises the library guard. The library unit tests can use the private seam under `cfg(test)`. Use the feature already declared at `rust/worker-core/Cargo.toml:20`. The deployed binary always reads kernel mountinfo. The existing own-user inventory spec still governs what a usable process sample means. Keep the host-sync finished-target wrapper in its owning lane and share removal guards via the existing crate.

## Tests

- X1 · E2 · B1 · new · `rust/worker-core/src/bin/pg_disk_hygiene/tests.rs` · `bind_mount_at_target_keeps_source_data`. Exercise real pressure selection with a same-device mount inventory fixture. Assert the candidate, content and original bind source remain, while a report still measures that device.
- X2 · E2 · B2 · new · `rust/worker-core/src/bin/pg_disk_hygiene/tests.rs` · `mount_added_before_the_locked_recheck_blocks_cleanup`. Start with an empty inventory and change it from the final protection callback with the lease held. Count inventory reads and assert the new mount is read by the real post-callback guard and no content is removed.
- X3 · E1 · B3 · new · `rust/worker-core/src/bin/pg_disk_hygiene/tests.rs` · `reclaim_on_one_device_does_not_hide_another_below_its_floor`. Simulate partial removal with error, a fresh recovered reading for one device, and a stalled sibling. Check immediate resampling, separate report results, and a stalled alert for the sibling.

- X4 · E2 · B4 · new · `rust/worker-core/src/cargo_pool_trim_tests.rs` · `guarded_remove_rechecks_mount_after_confirm`. Drive `rust/worker-core/src/cargo_pool_trim.rs::remove_guarded_if` directly with a confirmation callback that succeeds and introduces a same-device mount or makes the inventory unreadable. Assert both cases refuse deletion, preserve the bytes, and record no successful deletion. Run the existing sibling and nested mount regressions in the same library filter.

## Non-goals

Keep existing thresholds and timers. The rate-based hold item owns build admission and pause policy. Keep fresh-measurement and late-starting-build coverage in the affected suites.

## Acceptance

B1 proves mounted content survives. B2 proves the bin reaches the post-callback guard. B3 proves fresh measurements and independent device outcomes. B4 exercises the shared removal boundary against late mounts and unreadable inventory. Run both card commands on Linux with the ordinary debug test profile.

For implementation, record the deploy step in `changelog.d/disk-pressure-reclaim-followup.md`. Run the card check command on the designated work host.

## Open questions

- Q1. When no stable probe path on the candidate device can be verified, report the device unknown and skip it, or require an explicit configured probe path before admitting that device? Default is unknown-and-skip with a named report so the remaining devices can proceed.
