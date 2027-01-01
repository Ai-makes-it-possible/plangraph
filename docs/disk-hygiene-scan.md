# Disk hygiene under its time limit

One Linux pass of `pg-disk-hygiene` has a fixed time budget (`disk_hygiene_plan.rs::Budget`).
The pass spends it on the largest things first, ends with a named partial result when the time
is over, and keeps what it measured for the next pass.
For the space required at writer start, see [work drive backing](operations/writer-work-drive-backing.md).

## Order of a pass

1. Discovery.
2. Ended and merged clones of the work-copy registry, largest stored size first.
3. Build targets, by the size the last pass stored, then by their measured size.
4. Checkouts of finished runs, once, before the first candidate that is not a build target,
   also when every target was skipped.
5. The other candidates, then the cache sweep of worktrees.

A build target is a pool slot, a per-run target, a hand-writer `rust/target` or
`node_modules`, a folder named `target` or a recognized Cargo target. The hand-writer
output uses the age and per-device pressure rules in [the reaper guide](pg-reap.md#scheduled-hand-writer-cleanup).
It is eligible for deletion only when the host sets `PLANGRAPH_HAND_WRITER_APPLY=1`.
Generic maintenance skips checkouts in known hand-writer roots. Unreadable or
malformed hand-writer settings stop the pass before discovery, reclamation or
publication of a deletion preview receipt. Both initial removal and recovery check
the whole checkout after parking, using the same process evidence as the scheduled reaper.
A recovery preview checks the same checkout for live references.
A configured process helper must
certify that evidence, subject to the documented session-helper exceptions.
An interrupted deletion stays parked until a later pass can finish it.
Dependency links inside approved output are removed without traversing their
targets. Protection globs are matched against the original paths of parked
descendants before recovery unlinks any of them.

A run folder is one entry. It lies below the state folder `runs`, or the registry records its
checkout for a run. Its `__pycache__` and `.pytest_cache` folders are no candidates and the
cache sweep leaves its tree alone. The finished-run stage removes it whole: ignored files inside
those two folders do not block its proof. Any other ignored, untracked or changed entry blocks
it, also a file or link that itself has one of these names. The merged-worktree sweep keeps the
strict proof.

## Partial result

A probe, inventory, Git read or scan that ran out of time keeps its path as `run_budget` (in
discovery `discovery_budget`). It is no failure: it sets no error and no process-reader fault,
and the pass goes on with what it can. Every other error behaves as a fault. An item whose final
check did not finish is not removed. A clone count that ran out of time keeps its unreached targets as
`count_budget`; that reason does not make the pass partial, so a pass that freed nothing still
fails with the zero-progress error.

The report row has:

| Field | Meaning |
| --- | --- |
| `partial` | a time or listing limit left work for the next pass |
| `not_reached` | at most 50 of those paths with their reason, largest known first |
| `not_reached_count` | how many there are |
| `counted_targets` | measured or reusable allocated sizes of idle `target` and `rust/target` folders in writer and review clones |

A partial pass exits 0 unless a real error occurred. A partial pass that freed nothing below the
cleanup floor queues its alert as a complete one does, without the zero-progress error. A
complete pass with zero progress fails.

## What is kept between passes

With a per-drive cleanup limit, the pass ranks eligible Cargo target roots by
allocated size regardless of modification time. It requires complete process
evidence from the cleanup account and takes the existing target and build locks.
It checks for users at the original name and at the renamed location. A late user causes restoration
when the original name is vacant. The next pass revisits interrupted removals
while continuing to protect any replacement target. This includes parked pool
slots whose original names are vacant when the pool directory is at or below a
configured mount. A parking discovery fault is reported against the affected pool.
Untouched targets stay eligible for ordinary cleanup and pool-cap checks,
including replacements at the original names of recovered parked targets and
owned build artifacts whose enclosing target failed pressure-specific checks.
Ordinary cleanup applies its own process and ownership checks to those artifacts.
When pressure cleanup reports incomplete cleanup-account process evidence for a
target, ordinary reclamation also keeps that target and its artifacts for the pass.
Ordinary cleanup uses fresh inner free-space readings after pressure cleanup.
If a configured shared target is a symlink, cleanup frees the parked files
before creating an empty destination. A failed allocation leaves a receipt
and the parked directory for a retry.

The drive-pressure apply fixture checks that the default scanner reports an
unreadable child holding an artifact. With process evidence scoped to the
fixture, it also checks that an open artifact keeps its target and that closing
the descriptor allows removal.

Each action records the folder, allocated bytes, reason, and outer-drive space
before and after. A `partially-removed` action credits successful unlinks when
output remains parked for recovery. The outer and inner rows show this progress,
and the pass total counts it once. A preview accounts for the parked path and
its replacement separately. After cleanup, both filesystems are sampled again
for the receipt and pressure alerts. Final outer probes run independently within
a shared window of up to three seconds, capped at half the watchdog grace after
the cleanup deadline. Each worker timestamps its own reading as it is taken.
Each failed final probe queues its own alert, and the
journal summary names the affected mounts. The receipt marks a timeout with
`drive_size_not_sampled` and lists any retained reading and its Unix timestamp
in `outer_drive_probe_failures`. A timeout leaves the cleanup result intact.
Kept paths and cleanup targets belong to their innermost configured mount.

An apply pass writes `disk-hygiene-scan.json` in its state folder: per measured candidate the
device, inode, modification time, bytes, whether the measurement was complete and when it was
made. The target rounds record the paths they settled. The other candidates resume after the last
settled path in path order. A dry run only reads the file. A damaged position is reported as
`scan state reset` and the scan starts at the beginning.

- A complete size is reused while device, inode and modification time are unchanged and it is
  younger than 24 hours. An older stored size only orders the targets.
- A completed measurement, reusable size or definitive exclusion settles a path for the current
  round. An unmeasured floor skip, incomplete process inventory or interrupted measurement leaves
  it pending. The target rounds wrap when every target has had a turn.
- Entries of paths that are gone are dropped. Concurrent passes keep the last write.

Stored sizes only order the work. A removal needs the full proof, the lease and the process
check, as without the file.

Run records are listed once per pass for ranking. The check at the removal boundary reads them
again.

## The clone proof

The proof of a clone ends at the pass deadline and within the 30 s limit of one Git read; a read
past it is `TimedOut` and the clone stays. Its Git calls take nothing from the caller's `GIT_*`
variables.

## Idle clone build output

The `rust/target` of a clone in a hand-writer root goes once no file in that build output has
changed for 24 hours, at any free space, so it is gone long before a build guard's free-space line
is near. Edits to the clone's sources do not keep it. Clones go oldest first by the newest file in
their output. Output younger than 24 hours stays once the drive is at its floor.
Only that folder is removed, never the clone, its sources, commits or logs. A clone stays when any
process uses it (working directory, executable, open file, `CARGO_TARGET_DIR`, or a path on its
command line), when a build holds its lease, and under a root or clone named `basic-analysis` or
`Health`. A link to a clone counts once. The oldest output goes first, and each removal is logged
with its size. Removal needs `PLANGRAPH_HAND_WRITER_APPLY=1`; without it the pass only reports.

### Review clones, test leftovers and giving space back

Review clones under every configured work drive count like hand-writer clones: their `rust/target` goes by the same rule. Folders named like the generated temporary folders of test runs (`.tmp` and six letters or digits, `tmp` and eight) that hold no checkout go from scratch space after 24 hours. After an applying pass that freed more than 5 GiB, `fstrim` runs on each configured work mount so the disk image gives the space back; a mount that refuses it (no rights) is named in the pass actions and the pass does not fail.
