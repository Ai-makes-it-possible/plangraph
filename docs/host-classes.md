# Host classes

## Choosing the class for a new host

`skills/host-setup/SKILL.md` sets up a new computer and registers it. A computer that is
switched off at times, or that its owner also uses, gets `restricted`; a computer that is
always on and serves only the fleet gets `worker`. Under WSL the class sets the memory limit
only: every class gets all logical processors, at Windows priority `Idle`.
On every class a `plangraph.env` line written by hand wins over the host profile
([host tools](host-tools.md)), so write by hand only what this computer must set itself.

The class does not select setup work. The [fleet setup components](setup-components.md)
select hosts by platform, registry id and deployment role.

The class does not say what a computer serves either. The optional `serves` on its registry
entry limits what its spawner's [readiness](../deploy/systemd/README.md) requires.

## Host profile from measured drives

`plangraph host-profile propose HOST` prints a profile built from the work mounts of this computer
(ext4, xfs, btrfs or f2fs mounts that pass the build mount checks) and its system disk (the
`$HOME/.cache` folder, roles `tmp` and `cache`). Each drive gets a short speed test, a sequential
write and a read of a 128 MiB file bounded to four seconds each, never on a drive the profile
excludes; the drives are listed fastest first, the ones without a speed after them, the roomiest
first. Every role is `ordered`, so it uses its first drive that has room above `min_free_gb`, the
next one when that is full, and the first again after cleanup. `min_free_gb` is the space inside
the disk minus what its Windows drive has beyond 40 GiB, so that drive keeps 40 GiB free (50 when
nothing limits it). `--write` creates `configuration/hosts/HOST.toml`; the host-profile step of
every rollout does the same when the computer has none, and the new profile applies at the next
rollout. `--no-speed` measures without writing anything.

A profile that exists is never replaced. `propose` then prints `PROPOSE` lines: drives it does not
list (with the block to add) and a speed order unlike the file's.

On WSL the Windows drive behind a disk comes from evidence, never from a name: the `vhdx` of
`[drives.wsl]`, the registry entry (`Lxss` `BasePath`) of this distribution for the system disk, or
the free space of a Windows drive that shrinks when the disk is written to. The smaller free space
of the disk and that drive counts. Two different answers are a contradiction, and a drive with no
answer is unknown; the `host.drives` finding names both, and names a listed `min_free_gb` that is
more than 20 GiB below what its Windows drive needs.

The owner changes a drive in place: `host-profile show HOST` prints the drives and a reading of the
file, and `host-profile set HOST DRIVE_PATH [--order N] [--min-free-gb N] [--exclude REASON |
--include] [--expect READING]` moves the drive to position N, sets its floor, or excludes it with a
reason (no role uses an excluded drive, no speed test writes to it, drift ignores it). Comments and
other lines stay, the old file is kept beside it as `HOST.toml.before-set-READING`, and a change
quoting an older reading is refused.

## Migration

The version-1 registry remains external: no live hosts.json is committed or
provisioned here. Existing registries need no migration: omitted `class` defaults
to `worker`. Explicit values are `worker` and `restricted`; unknown values fail
parsing. Examples specify the label explicitly, but the schema keeps it optional.

`restricted` limits max_runs/max_writers/max_seats/max_sessions to 4/2/2/5
and requires mem_floor_mb >= 6144. Zero writer, seat and session subcaps remain
valid; max_runs must still be positive. Worker numeric validation is unchanged.
Policy follows the label, never a host id. The R8B L2 worker-cap seed of 5 is a
different counter and cannot widen max_runs.

Class is not an admission counter: existing slot admission uses parsed caps,
queues at full caps or below the memory floor, and retains its existing fairness.

HOST-AGENT owns collection, service and platform support; HOST-SAMPLES-API owns
ingest and storage. B consumes their payload and authoritative run records for
metrics/count; C owns web rows. This slice adds no sampler, deployment, persistent
service or R8 routing. Merge A, then B, then C from refreshed origin/main, each
with green CI and independent ACCEPT. Only C plus neighbour integration completes
the keeper item.
