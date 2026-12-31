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
(ext4, xfs, btrfs or f2fs mounts that pass the build mount checks), the one with the most free
space first. `--write` creates `configuration/hosts/HOST.toml` and never replaces an existing
file; the host-profile step of every rollout does the same when the computer has no profile, and
the new profile applies at the next rollout. On WSL a drive named for its Windows drive
(`pgwork-e` is on E:) is shown with the smaller of its Linux free space and the free space of that
Windows drive, read from the Windows mount `/mnt/e`. A drive whose Windows drive is not known is
marked in the proposal and by the `host.drives` finding, because its Linux free space may promise
more than is there; name its disk file in `[drives.wsl]`.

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
