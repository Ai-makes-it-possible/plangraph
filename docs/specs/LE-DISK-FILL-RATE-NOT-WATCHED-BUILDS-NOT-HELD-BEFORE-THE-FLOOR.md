# Hold builds before a work filesystem reaches its disk floor

plan_source — Supplied LE-DISK-FILL-RATE-NOT-WATCHED-BUILDS-NOT-HELD-BEFORE-THE-FLOOR item contract for sb10-1102, ordered on 21 December 2026. D-6979 and D-7353.

base commit — `38e38aaee`

card SHA-256 — `f25fbc8f988b5466cb4e05b6f787533807466856c50953b87a46a304a4b8c378`

tree SHA-256 — `67459d5d4af7a0cb32c3c92b0d876acb2d577e7d553920bc25e1055c1a77e260`

evidence_after_deploy — On the workstation use a bounded fill drill and record the hold, cleanup, alarm and resume in the local journal, fleet status and Keeper alert. Confirm the old transient guard is retired after the installed guard readback.

## Objective

Detect fast loss of free space per work filesystem, hold affected builds and start cleanup before the configured floor.

## Decision sources

Read the registry host's work/build mounts through `rust/worker-core/src/cargo_build_target.rs::inventory` and configured paths, and measure by filesystem via `rust/worker-core/src/work_disks.rs::mounted_space`. Deduplicate aliases using device identity. Sample every configured work filesystem at intervals of at most 30 seconds. Use the existing effective admission floor for each configured drive. Its byte floor comes from `Drive.min_free_gb` (5 GiB when omitted) through `rust/worker-core/src/host_profile/drive_policy.rs::DrivePolicy::floor`. Where the same filesystem has several applicable work/build entries, use the highest effective floor. Apply the same configured percentage, or the legacy 10% default for unprofiled lists and no percentage default on profiled lists, through `rust/worker-core/src/host_profile/drive_policy.rs::minimum_percent`. For projections use the greater of the configured byte floor and the ceiling of total bytes times the effective percentage divided by 100. This is byte-equivalent to `rust/worker-core/src/disk_runtime.rs::DiskSpace::meets_floor`.

Store only hold and resume in the profile as whole byte counts. Require `0 < effective admission floor < hold < resume <= total bytes` before enabling guard actions for a device. Treat invalid order as a named configuration refusal and keep any existing hold. Use free byte differences over bounded monotonic sample time. Hold when available bytes are at or below the hold threshold, or a valid falling rate reaches the effective admission floor within ten minutes. Resume only at or above the resume threshold and after a safe projection. The independent 2 GiB runtime stop and disk hygiene defaults of 5 GiB alarm and 10 GB cleanup retain their existing roles. [rust/worker-core/src/host_profile.rs:72, docs/operations/spawner-disk-admission.md:23, docs/operations/spawner-disk-admission.md:133, docs/host-tools.md:241] A missing reading cannot release an existing hold. The historical lesson was grouped under the controller disk lesson, but the latest incident requires workstation-wide rate and visibility coverage. The existing `docs/specs/FILESYSTEM-DISK-ALERTS.md` still owns percentage crossings, and `docs/specs/PLACEMENT-DISK-ADMISSION-COUNTS-A-COLD-PRIVATE-TARGET.md` owns capacity reservations.

## State and ownership

One service owns the last samples and active hold per device. Persist transition time, reason, projected minutes, cleanup request and exact paused process/scope identities with a private atomic replacement. Record intent before pausing and verify identity and target device before each pause and resume, including after restart. Existing identity and lease guards determine managed run ownership. Never signal another user, an unknown owner, the launcher, or a previously stopped job without a matching guard-owned identity. Uncertain or stale data yields a named state, preserves known holds, and cannot authorize further process changes using stale identities. If the cleanup unit is already active, record that invocation rather than starting another. Maintain transition delivery state keyed by host, device and transition so repeated samples neither flood the bus nor drop a pending Keeper alert.

## Call paths

- E1. Installed disk sampler and cleanup trigger. The new manifest-managed service loops at the required cadence and invokes the existing `pg-disk-hygiene.service` on the same pass as a hold. Use a separate bounded trigger so slow cleanup cannot stall sampling.
- E2. Build admission and owned pause. Read held device state through `rust/worker-core/src/cargo_build_target.rs::resolve_child` and the native placement path in `rust/pg-spawnd/src/placement_admission.rs::measure`. Reject new build-role work against that device with an explicit retryable hold reason, and use verified run ownership to pause the youngest eligible builds on that device. Resolve Q2 before extending coverage to hand-started builds.
- E3. Fleet and attended reporting. Project hold and resume evidence through `rust/pg-spawnd/src/fleet_snapshot.rs::build` and the disk check inbox. Fan transitions to the existing fleet bus and Keeper alert path used by disk hygiene. Include filesystem, free space, rate, reason, elapsed time and affected managed run IDs.

## Reuse

Reuse the pure filesystem probe and active process protections, and the existing disk-hygiene deployment and outbox path. `rust/worker-core/src/disk_watermark.rs::record_configured` remains the existing percentage sampler. The separate short-cadence owner covers rate and pause reconciliation, with no duplicate cleanup implementation. Sequence deployment after DEPLOY-F3-DISK-HYGIENE-INSTALLABLE and the host-sync documentation changes.

## Tests

- X1 · E1 · B1 · new · `rust/worker-core/tests/disk_fill_guard.rs` · `falling_disk_holds_youngest_and_triggers_cleanup_before_floor`. Drive the service owner with fake free-space readings falling two GiB per minute. Assert hold within a sample, same-pass cleanup, no peer-device pause and resume at or above the profile resume line once the projection is safe. Capture the emitted bus and Keeper outbox rows and verify deduplication on repeated samples.
- X2 · E2 · B2 · new · `rust/pg-spawnd/src/placement_admission_tests.rs` · `placement_refuses_held_build_device_but_keeps_healthy_peer`. Drive production host admission with two devices, healthy-peer fallback, missing sample and held state. Assert the refusal carries the hold reason.
- X3 · E2 · B3 · new · `rust/worker-core/tests/disk_fill_guard.rs` · `restart_resumes_only_guard_owned_identity_on_the_held_device`. Simulate crash before hold confirmation, PID reuse, an externally paused child and a managed paused child. Assert the correct reconciliation and safe signals.
- X4 · E3 · B4 · new · `rust/plangraph-cli/src/oversight/checks/disk_tests.rs` · `disk_hold_and_resume_reach_the_attended_inbox`. Feed hold, repeat and resume into the normal check. Assert one finding with held age and reason, then a recovery. The sampler fixture verifies bus and Keeper enqueue.

- X5 · E1 · B5 · new · `rust/worker-core/src/host_profile/tests.rs` · `fill_guard_uses_effective_admission_floor_and_rejects_bad_order`. Exercise the shared floor resolver with a drive byte floor, an explicit percentage that dominates it, a legacy ten-percent default and a profiled drive without a percentage override. Assert percentage rounding, the strongest floor among aliases, the hold and resume equality boundaries, and refusal when hold equals floor, resume equals hold or resume exceeds device capacity.

## Non-goals

The hand-writer reaper and pressure reclaimer retain ownership of candidate selection and deletion. Percentage-alert deduplication stays with the filesystem watchdog.

## Acceptance

Require B1 to B5 and the deployed drill evidence. Remove the transient stopgap only after the installed replacement demonstrates recovery. Resolve Q1 to Q3 before dispatch.

For implementation, record the deploy step in `changelog.d/le-disk-fill-rate-not-watched-builds-not-held-before-the-floor-followup.md`. Generate the exact rule files in the card following `CONTRIBUTING.md:517`. Map `rust/worker-core/src/disk_fill_guard.rs`, `rust/worker-core/src/bin/pg-disk-fill-guard.rs` and `rust/worker-core/tests/disk_fill_guard.rs` to `docs/host-tools.md`. Map `deploy/systemd/pg-disk-fill-guard.service` to `deploy/systemd/README.md`. Run the card check command on the designated work host.

## Open questions

- Q1. Which profile values apply beyond the recorded workstation hold and resume lines? Options are explicit hold/resume values per participating host or repository hold/resume defaults derived from the effective admission floor. Neither option needs a new floor setting. Default is explicit profile values, with an inactive named state on unconfigured hosts until the owner sets them.
- Q2. Which build ownership qualifies for pause beyond managed jobs? Options are managed process groups with validated run identities or managed plus opt-in hand build scopes. Default is managed jobs only, with unowned builds accounted for in the report and no unsupervised signaling.
- Q3. How many youngest builds pause per sample? Options are one per sample until the growth stops or enough verified builds to satisfy a measured recovery target. Default is one with a fresh measurement on the next pass.
