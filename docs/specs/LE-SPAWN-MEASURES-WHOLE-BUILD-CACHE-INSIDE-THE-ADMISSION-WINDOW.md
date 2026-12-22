# LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW

- plan_source. Supplied keeper digest for `plangraph:LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW`.
- base commit. `0e776bf89b7df417f18b92a61da7fc8b6d2a88e4`.
- card SHA-256. `008c7ca4d6cb36b3f2c0472462ab4d44cc6a72ad5b5b1ab90f16c0fb426d8d22`.
- tree SHA-256. `ceffb56c6efad9f30d63c0959fcd815d228382705e0dc8a28cc0a1fce8d11fdc`.
- evidence_after_deploy. On the host that showed the fault, five writer starts in a row are admitted or queued within 60 s.

## Objective

A writer start never fails because measuring the build cache takes longer than the 180 s admission window.

## Decision sources

The keeper item: on 2026-12-22 three native writer starts ended `base_admission_timeout` while admission walked a 39 GB cache on a loaded disk, and two left a supervisor alive, one holding the exclusive cache lease. D-7207 freezes Python and D-7358 bounds the changed Python lines.

## State and ownership

`rust/worker-core/src/cargo_size.rs` owns the size of a Cargo target and the one traversal that `disk_watermark::allocated` shares. A finished walk is stored as `<target>.plangraph-size.json` with the target path, directory identity (device, inode, creation time), allocated bytes and time. A record whose identity differs is ignored. Every walk holds the lock `<target>.plangraph-size.plangraph-lock` exclusively, so one walk per target runs at a time; a probe holds it shared while it reads the record.

### Size reading contract

1. A start never walks. It reads the stored measurement and writes its age in seconds on stderr. The measurement is taken outside the start.
2. No measurement. The start begins the detached recorder and refuses with `disk_low: ... not measured yet; a background measurement is running`, which queues a native writer. `pg-spawnd host cargo-size` exits 75 for this refusal and only for it, and only when its own recorder started or a walk holds the measurement lock; another probe is no walk. It begins no second recorder while a walk holds that lock. It decides "no measurement" under the lock and never overwrites a measurement. A recorder waits up to 1 s for probes to release the lock.
3. Failures of the measurement. A record that cannot be written, a recorder that cannot start and a walk that failed are errors, not "not measured yet", also when an older value exists. A failed walk is stored in the record and answers as an error until a walk succeeds; each probe that meets it begins another recorder. When the result of a walk cannot be stored, the older record is removed or emptied, so it does not answer again; a file system that refuses that too keeps it.
4. Old measurement. One older than 600 s still answers, after the recorder started, or while a walk is running. `pg-disk-hygiene` records the shared targets and pool slots on its 30 minute timer, within that run's five-minute pass deadline.
5. Trim and deletion. A stored measurement never decides a deletion. While the target's own lease `<target>.plangraph-lock` is held exclusively (the only state in which a target is trimmed or deleted), only a walk finished and stored during this call answers. The launcher takes such a reading before it trims a target and again after pruning; without one nothing is deleted. The low-space cleanup reads no size, so a disk too full to store a record is still reclaimed.
6. Time limit. Every answer comes within 10 s: the whole reading, from the canonicalization of the target and the opening of its lease file on, runs on a thread that is given up.
7. Callers. A missing, slow or failing helper is a `disk_low:` refusal at admission, the runtime disk monitor and the pre-push trim. The one exception: the runtime monitor lets a running writer continue on exit code 75 (a target recreated during the run); it begins the recorder and samples again.
8. Low disk. A writer start first passes the disk floor as a start without a build does, on the drive it will use (the checkout itself where no work drive applies) and without reading any cache: the low-space cleanup runs once at most, and a floor still unmet raises the floor alarm and refuses. Only then are the primary and the extra caches read, and the cap binds as in the normal case.

## Call paths

`host_ready.cargo_target_size_gb` runs `pg-spawnd host cargo-size <path>` with a 45 s process timeout and turns a missing helper, a timeout or a failed command into `OSError` with a `disk_low:` message. The command writes a refusal on stdout, where the launcher takes it, and on stderr, which the launcher passes through to the start's log. The recorder is `pg-spawnd host cargo-size-record`, started detached; it leaves a running walk to finish. Each walk under a trim lease writes its seconds on stderr.

A walk inside a call is made only for the callers that hold the exclusive lease: the pre-push trim, the reclaim of an over-cap target (also the one admission runs before a start) and the removal of an idle legacy cache or pool slot. A reading of a target that another process is trimming takes the same walk, because the command sees only the lease. `pg-disk-hygiene` calls `record_shared` after its report is written.

## Reuse

`cargo_cache::try_exclusive_lease`, `cargo_cache::try_shared_lease`, `cargo_cache::shared_cache_roots`, `cargo_build_target::inventory`, `cargo_pool::try_pool_slots` and `run::record_io::atomic_write_private_in_existing_dir`.

## Tests

`cargo test -p pg-worker-core --lib cargo_size` covers allocation counting, a directory that vanishes mid-walk, a stored measurement with its age, the 600 s threshold, a missing measurement, a recorder that cannot start, a failed walk, one that cannot be stored, a running walk, a probe beside another probe, a replaced target, the walk under the exclusive lease (answers, never ends, cannot start, fails), a record that cannot be stored, the time limit, the hygiene time limit, pool slots and an unreadable cache. `cargo test -p pg-worker-core --lib worktree::disk::tests` drives admission below the disk floor (one cleanup and the alarm, with and without a cache that has no measurement) and the runtime monitor over a target that has no measurement yet. `a_start_reads_the_stored_size_and_a_deletion_walks_within_ten_seconds` in `rust/pg-spawnd/tests/host_tools.rs` runs the built `pg-spawnd`.

## Non-goals

Choosing what to delete, the pool trim walk after admission, the duration of a reclaim removal, and ending the supervisor process when the admission window closes. The last needs new supervisor logic in frozen Python and stays open on the item. A target that takes longer than 10 s to walk is not trimmed by the launcher; `pg-disk-hygiene` still reclaims it. An admission or monitor decision may lag the size of a target by the age of its measurement.

## Acceptance

No start walks a Cargo target unless it has to trim it. A start is admitted from the stored measurement or queued with the named reason, and no deletion follows a stored reading. The deployed `pg-spawnd` must carry `cargo-size` before or with the Python change.
