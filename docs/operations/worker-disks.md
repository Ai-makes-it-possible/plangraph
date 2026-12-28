# Worker disk rollout

## Dell data drive

NOTE Dell host session. Verify that `/mnt/data` is the ext4 data mount and is writable
by the worker account. Set `env.PLANGRAPH_WORK_MOUNTS` to `/mnt/data` in the host
registry so host readiness checks the mount and its free-space floor. Preserve the
checkout on its current filesystem and point `state_dir` and the repository's
`worktrees_root` to dedicated directories on the mounted disk.

NOTE Dell host session. Quiesce writers and seats. Save the existing registry and
`dell_writer.remote.sh` with timestamped backups. Move existing state, scratch,
caches and archive directories aside as rollback copies before copying data to the
new locations. Keep Git worktree registrations valid by moving registered worktrees
with Git or keeping their original paths through a symlink. Point the spawner's
`PLANGRAPH_SPAWN_STATE`, `PLANGRAPH_CARGO_TARGET_DIR`, `TMPDIR`, `CARGO_HOME`,
`PIP_CACHE_DIR`, `npm_config_cache`, and `UV_CACHE_DIR` at their respective
directories on the data mount. Apply the same environment to the Dell wrapper
for writers and seats, and point the archive at its data-drive directory.

NOTE Dell host session. Record the backup paths and run one lightweight probe.
Record the actual worktree, cargo target, scratch, package caches, archive and
run record paths. Measure root and temporary filesystem usage before and after
ten probe runs and include the readiness mount output with the results.

NOTE Dell and workstation host sessions. Put the data-drive target in the host environment
as `PLANGRAPH_CARGO_TARGET_DIR` (a real directory, never a symlink: the fast-check pool refuses
a symlinked pool), in the file read by the spawner and the plangraph units and in the
environment `fleet-launch` runs under. The spawner, `plangraph fast-checks`, preflight and
`fleet-launch` resolve that one setting; `fleet-launch` hands it to the session as
`CARGO_TARGET_DIR` unless the caller set one, and no launcher creates
`~/.cache/plangraph/cargo-target` while it is set. A worktree under `.claude/worktrees` holds no
`rust/target`; `pg-disk-hygiene --apply` removes one only when it is eligible under the cleanup rules in
`docs/operations/spawner-disk-admission.md` (ignored and untracked, not pinned or live, no running build,
idle long enough). Cargo targets under
`~/.cache/cargo-target` and `~/.cache/pg-target-warm` untouched for 24 hours are removed by
`pg-disk-hygiene --apply`, and the disk watch alert at 85% used names the three largest
directories of the host.

## Workstation work drives

NOTE Workstation host session. Record root usage and inspect dry-run output from
the merged-worktree sweep and disk hygiene before running either in apply mode.
Record reclaimed bytes and the resulting WSL root usage.

NOTE Workstation host session. D:, F:, G:, and H: are all approved for WSL work
data. Provision ext4 virtual disks on the drives in use. Start with builds and
caches on D: and worktrees on F:. Give each virtual disk a fixed WSL mount path,
such as `/mnt/work-d`, `/mnt/work-f`, `/mnt/work-g`, or `/mnt/work-h`.
Create a writable `plangraph/worktrees` directory on each mount offered for
worktrees and put those colon-separated paths in `PLANGRAPH_WORKTREE_MOUNTS`.
Keep the spawner environment and the feeder's `plangraph.env` (or the file
named by `PLANGRAPH_ENV_FILE`) in sync. Admission chooses the eligible
filesystem with the most free bytes. The default floor is 5 GiB and 10% free.
A new writer's default percentage is capped at 60 GB, and its start also meets the
[start demand](../writer-feeder.md#free-disk-for-a-new-start). Set
`PLANGRAPH_DISK_MIN_FREE_PERCENT` to adjust the percentage. Size each virtual
disk to leave headroom on its backing Windows drive and check usage on both
layers so neither reaches 100%.

NOTE Workstation host session. Point `PLANGRAPH_CARGO_TARGET_DIR` and package
cache environment variables at dedicated directories on the build mount.
Configure every provisioned work mount in registry `env.PLANGRAPH_WORK_MOUNTS`
and point the hygiene and sweep units at the configured worktree roots. Include
`PLANGRAPH_WORKTREE_MOUNTS` in their environment so the sweep can match work
trees to the corresponding run records. Verify
`pg-spawnd host work-disk`, the recorded paths and disk usage, refusals at the
floor, and admission of 15 parallel writers.

## Reclamation and reporting

NOTE Dell and workstation host sessions. Install and enable the 30-minute
disk-hygiene user timer and the merged-worktree sweep timer. Configure their pin,
claims, run state and root paths. Inspect the dry run and record a real cleanup
with freed bytes. Give the heartbeat collector the newest `disk-hygiene.json`
report for that host and surface its `alarm` or failure.

The hygiene report's `free_bytes` is the lowest final free-space sample, with
its mount in `free_bytes_mount`. Each device names the sampled `root` and the
mount point, and reports start and end samples and reclaimed or projected bytes.
A pseudo filesystem participates when it is a configured hand-writer filesystem
or hygiene discovers an owned cleanup tree there. A tmpfs that holds the account's
test scratch can therefore contribute a pressure reading. The first Linux invocation writes the deletion preview even
when the service requests apply. Deletion also requires the per-host setting
`PG_DISK_HYGIENE_DELETE=1`. The `kept` rows give the paths and reasons for retained caches.
Zero bytes reclaimed below a device's cleanup floor queues a Keeper routing
alert in both preview and apply. Pressure alone makes a complete apply pass fail and lets a
preview succeed. Positive reclamation that leaves a device below its alarm
floor queues an alert and allows the run to succeed if no other failure occurred.
Each alert names the affected mount and lists up to five kept paths with their
reasons. The stall watchdog retries delivery from the private outbox until
Keeper acknowledges the event ID. A pass that ran out of time is partial, not
failed (see [disk hygiene under its time limit](../disk-hygiene-scan.md)).
Failed final outer-drive probes also queue a Keeper alert for each affected
mount, even for drives without an alarm floor. If a timeout leaves an earlier
reading, the alert gives its value and original Unix timestamp.

The timer records `started_at`, `time_to_first_removal`, and
`first_removal_deadline_missed` alongside the device report. The first-removal
timestamp covers a cache unlink or Git worktree removal attempt. Use the matching
invocation's NDJSON row (in `disk-hygiene.ndjson` or `disk-hygiene.ndjson.1`) to assess the 240-second first-removal deadline during
an observed overlapping build. Keep the live evidence gate open until a
pressured overlapping invocation is measured.

The timer emits an alert when a monitored filesystem is used strictly above 85%. The alert
lists up to five configured directories by allocated bytes.
`disk-watermarks.json` keeps one row per crossed device, keyed by device, with the time it was
measured. Diagnostics start after reclamation and share the pass deadline.
A completed measurement can be reused for the same root when it has no nested
diagnostic roots. If the deadline interrupts the scan, the previous rows stay
available. A sample at or below 85% drops its row on a completed pass. The flow
watchdog reads these rows locally (see `docs/flow-watchdog.md`).

### Build pressure sampler

The sampler integration fixture supplies a temporary runtime and build root
and uses a fixture `systemctl` to observe cleanup requests.
The in-process hygiene pass tests that need a cleanup feed it a disk sample with
nothing free, so the free space of the test computer does not decide them.

The manifest ships `pg-disk-pressure.timer` as a user unit. Every 20 seconds it
runs `pg-disk-hygiene --sample-pressure`, which samples the root, checkout
(`PG_REPO`), worktree, hand-writer and build filesystems by device. A configured mount is
measured even when its worktree container has yet to be created. Oversight checks the sampler's timer
for failures and late ticks. Set `PG_DISK_FLOOR_GIB`,
`PG_DISK_HOLD_GIB`, and `PG_DISK_RESUME_GIB` in the disk hygiene environment
to override the default 5, 10 and 15 GiB lines. The hold starts at the hold line
or when two consecutive samples project crossing the floor within ten minutes.
It clears once the device reaches the resume line and the projection clears.
An unavailable configured mount or a device identity change during sampling
preserves an established hold. A complete
sample retires device IDs that disappeared after a mount was reconfigured.
Set `PG_DISK_CLEANUP_FREE_PERCENT` in `disk-hygiene.env` to request hygiene when
any sampled filesystem falls below its own free-space percentage. The default is
15%, with accepted values from 1 to 99. This request is independent of build and
writer admission. Linux and WSL measure free and total space on the mounted
filesystem that contains each path.
If hand-writer settings are unreadable or invalid, the sampler still records
explicitly configured writer roots and other known devices, keeps holds for
unsampled devices, and reconciles build pauses from that snapshot. A held device
still requests cleanup. The hygiene pass stops before discovery, and both commands
report the settings error.

### Per-drive hygiene limits

Set optional `alarm_free_gb` and `cleanup_free_gb` alongside `min_free_gb` in a local
host profile's `[[drives]]` entry. For example, a drive can set `alarm_free_gb = 17`
and `cleanup_free_gb = 23`. These values are GiB. Each omitted key leaves its
additional hygiene trigger disabled. The profile rejects a cleanup limit at or
below its alarm limit when both are set.

For a WSL drive, both limits read the Windows filesystem holding the profile's
`vhdx` file. The sampler requests the hygiene service when a configured limit is
crossed or its drive cannot be read, even when all inner filesystems are healthy.
Hygiene reports a failed reading as an alarm and an error. Untouched targets
remain eligible for ordinary cleanup under inner-drive and Cargo pool limits.

The cleanup limit authorizes an attempt to clear idle configured Cargo output,
including the shared target and the plan-order test target. Fresh output is
eligible only while free space is below the cleanup limit. The existing dry-run,
host release, and apply switches govern deletion.
When mounts are nested, the innermost configured mount owns each target and its
kept-path entry. Pressure cleanup preserves the mount directory itself and can
recover parked Cargo pool slots beneath it. Pressure discovery reads parking
folders only for pools at or below a configured mount and reports a parking fault
against its pool while continuing discovery. Interrupted deletion and failed
link repair preserve the credit for successful unlinks. Ordinary cleanup starts
with fresh inner-device readings and can reconsider targets that failed
pressure-specific checks. A target and its artifacts stay protected when a
build lock cannot be verified or the cleanup account's process evidence is
incomplete. Verified session helpers remain in the inventory report. Scoped
references from other unreadable own-UID processes keep the output they name.
The pressure skip names an unscoped blocking process when its PID is known.
Reclamation and final probes timestamp the free-space read before
mount revalidation. The receipt names each mount whose final probe timed out
and retains the last valid reading and its original timestamp.

### Build admission holds

The hold closes native and child Cargo placement and requests
`pg-disk-hygiene.service` immediately. Hygiene raises the cleanup floor on
the held device to at least its resume line. If reading the pressure ledger
or its configured limits fails, hygiene reports the error and uses its ordinary
cleanup floors. The normal timer still performs periodic maintenance.
The sampler keeps its latest device readings in
`disk-build-pressure.json` under `PLANGRAPH_SPAWN_STATE` and queues hold, resume
and floor alerts for both routing and the attended inbox through the existing
host-link bridge. Both inboxes receive independent delivery receipts. Give the
sampler, hygiene, builds and watchdog the same state directory.

Set `PG_DISK_PAUSE_BUILDS=1` to pause running builds on held work devices. Each
tick selects the youngest running Cargo build under a verified configured work
root on each held device and pauses its observed process tree. It uses
`--target-dir`, `CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR`, then the
build's current directory, in that order. Paused builds keep their leases.
While held, the sampler retries stops for recorded tasks that are still running
or blocked in disk I/O and visits their newly observed descendants. It resumes
recorded tasks after recovery or opt-out, including tasks with a pending stop.
Releasing recorded tasks uses their saved identities and works even when
the sampler cannot inspect its own process ancestry.
If the pause journal cannot be read, the sampler logs a warning, preserves it
and retries on the next tick. Only verified task identities receive signals.
The sampler excludes its own process and ancestor builds from pause selection.
Each tick also observes stopped Cargo and rustc processes owned by the worker
account. An observed stop lasting more than ten minutes queues one host alarm
through the same routing and attended inboxes. A gap longer than 81 seconds
restarts the observation clock for unreported stops, allowing three missed
20-second ticks plus the one-second accuracy window. A reported alarm stays
active across gaps while any build that triggered it remains stopped. When those
builds clear, the sampler writes one recovery line to the journal. Other builds
can trigger a later alarm on their own observation clocks. If a legacy snapshot
holds an alarm with reset clocks, the sampler carries it for the stopped identities
in that snapshot until they clear.
The pressure CLI smoke test uses a disposable Cargo process and a local
cleanup-command fixture to exercise hold, opt-in and opt-out through
`pg-disk-hygiene --sample-pressure`.

## Build caches

The host profile keeps the shared compiler cache on the build drive. Size the
service cache so it and active Cargo targets leave the configured free-space
floor. Check the effective wrapper, cache directory and cap with a small
spawned Cargo build. See [host compiler cache setup](../host-tools.md).

NOTE Watchdog host session. Give each host's `disks` array one `{device, used_percent,
consumers}` sample per configured work mount, root and temp filesystem: `device` is the `st_dev`
of the sampled path, `consumers` the five largest directories on that filesystem. The legacy
`work_used_percent` array names no filesystem and only raises a bare alert; a collector that still sends it must send it on every row (`[]` when there are no work mounts), because an omitted list does not end an alert. On the single-disk worker, inspect the
worktree and cache reports, reclaim eligible data and measure usage below 85%.

## WSL cache guard

NOTE Host-sync session. Install a root-owned `pg-spawnd` in `/usr/local/bin`.
Run `host-sync --install-wsl-guard POLICY HOST` as root on the selected host
using the fleet launch policy and host name. The command installs the system
unit files only for entries with `memory_source = "windows"` and writes
`PG_WSL_FREE_MB` in `/etc/plangraph/wsl-cache-guard.env` from the optional
`cache_guard_min_free_mb` placement field, which defaults to 20480.

NOTE Workstation host session. Check Windows interop from the system service.
Enable the timer and run the 30-minute Cargo and pytest probe. Confirm Windows
free physical memory stays above 12 GiB and the launcher admits the workstation
on every probe. Inspect the guard's before and after samples, then retire the
temporary timer on the orchestration host once the replacement is verified.

### Ended run processes

The Linux disk-hygiene unit first runs `pg-disk-hygiene --reap-ended-processes`.
Set `PG_ENDED_RUN_PROCESS_ROOTS` to canonical hand-writer, review or brief
directories, separated by colons, and set a positive
`PG_ENDED_RUN_PROCESS_MIN_AGE_SECS` for orphaned anchors. A host with empty
roots reports that the pass is disabled. The example age is one hour.
Protected project paths are excluded from root enrollment and candidate
selection, including reserved names and entries in `protected-projects.json`.
The feeder reads the reserved names too and
[never starts a writer](../writer-feeder.md#what-is-taken-first) for those
projects. Entries in `protected-projects.json` apply to cleanup.

Read the first scheduled tick with `journalctl --user -u pg-disk-hygiene.service`.
The `ended-run-process-reap` JSON rows record mode and disposition, plus the PID,
monotonic age in seconds, executable basename and proven run ID for each candidate.
Review those rows before setting `PG_ENDED_RUN_PROCESS_APPLY=1` on the host.
The process gate is independent of filesystem apply. An incomplete process pass
is logged and the service continues with filesystem hygiene. A process that ends
while its `/proc` files are read is left out; a living process that cannot be
read stays an error. The same holds for a process that ends between the read of
its `stat` file and of its owner.
An owner lookup that is refused (EACCES) keeps the process listed, ineligible for cleanup.
The age is 0 when the start tick lies after the sampled uptime, which is rounded down to a tick.

An ended local run requires a terminal record, departed writer identities and
a verified process group. Live or resumable records, checkout ownership
conflicts, interactive sessions and active watchers protect their groups.
A session cgroup or an unverified supervising service can protect a process
even when it has no controlling terminal and the run record is terminal.
Apply holds the writer-supervisor lock and any existing writer-control lock
through the final readback and sends signals through Linux pidfds. An unavailable
supervisor lock defers the run. TERM gets a shared five-second grace period.
A surviving member gets KILL only after the group and ownership are checked
again. The pass has a 30-second budget.

The same pass also looks after the folders of leg probes, the direct folders
`plangraph-leg-probe-*` of its temporary folder (`TMPDIR`, normally `/tmp`) that
belong to its user. A process group is an orphan of a probe only when every
member works inside that folder, started within the minimum age after the folder
was made, is older than the minimum age, and was adopted by init or the user's
service manager. The kernel gives the boot time in whole seconds and a start in
whole ticks, so a start may read up to one second and one tick before the folder;
a refusal prints both times and their difference. A live launcher, a terminal session, a service's own control
group, a protected path of any member or a run record that still owns the folder
keeps the group. Orphans are stopped like other candidates, also a detached one
whose probe folder is already gone.
A probe folder is removed once it is older than the minimum age, no live process
works in it or names it, and no run that still owns it points there. The removal
is refused when a process holds a file under it, when it holds a mount, a
protected project or a repository of one, or when anything in the folder changed
since the pass listed it (inode, size or change time, so a kept old time counts). A report names the same refusal instead of
`would-remove`. The rows
carry `probe_folder` with `would-remove`, `removed`, `protected` and its reason,
or `removal-error`. Probe cleanup runs under the same two settings as the rest of
the pass: roots enable it and `PG_ENDED_RUN_PROCESS_APPLY=1` allows signals and
removal.

For one supervised tick, the operator may put boot-scoped legacy orphan
evidence in the private service environment as `PG_ENDED_RUN_PROCESS_ORPHANS`.
Each JSON array entry has `boot`, `pid`, `start_ticks` and, for `tail` pipelines,
the exact canonical `outbox` path. Enroll only identities independently
verified as unattended. Remove the enrollment after the tick. Record the
installed release, effective unit, pre-tick PID identities, journal outcomes
and post-tick readback in private rollout evidence. Record verified prior
exits separately.

The same pidfd signalling ends a session that the caller itself started: the
agent inventory's measurement sends KILL to every process of its own session,
in whatever process group of it, before the inventory is printed.
