# LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW

- plan_source. Supplied keeper digest for `plangraph:LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW`.
- base commit. `0e776bf89b7df417f18b92a61da7fc8b6d2a88e4`.
- card SHA-256. `95170f5567069c1905eda3e49e2fe996d73683f10f6518e5ca96cfef3c288b72`.
- tree SHA-256. `8bad64dd8fb3abbc851473082239aca56979c3e46184a84e41253af26a7cc6de`.
- evidence_after_deploy. On the host that showed the fault, five writer starts in a row are admitted or queued within 60 s.

## Objective

A writer start never fails because measuring the build cache takes longer than the 180 s admission window.

## Decision sources

The keeper item: on 2026-12-22 three native writer starts ended `base_admission_timeout` while admission walked a 39 GB cache on a loaded disk, and two left a supervisor alive, one holding the exclusive cache lease. D-7207 freezes Python and D-7358 bounds the changed Python lines.

## State and ownership

`rust/worker-core/src/cargo_size.rs` owns the size of a Cargo target and the one bounded traversal that `disk_watermark::allocated` shares. A finished walk is stored as `<target>.plangraph-size.json` with the target path, directory identity (device, inode, creation time), allocated bytes, time and walk duration. A record whose identity differs is ignored. Every walk for admission or a record holds the exclusive lock `<target>.plangraph-size.plangraph-lock`, so one walk per target runs at a time.

### Size reading contract

1. Limit. A caller gets an answer within 10 s whatever the file system does. The reading runs on a thread that is given up at the limit; the limit does not depend on the progress of any directory read.
2. Stored readings. A stored reading may admit or refuse with a named reason. It never decides a deletion. While the target's own lease `<target>.plangraph-lock` is held exclusively (the only state in which a target is trimmed or deleted), only a walk finished during this call answers. The launcher takes such a reading before it trims a target and again after pruning; without one nothing is deleted.
3. Failures. A missing, slow or failing helper is a `disk_low:` refusal at every caller: admission, the runtime disk monitor and the pre-push trim.
4. Refresh. A caller never writes a record it did not walk itself. A recorder that cannot store its walk fails, and a refusal without a record says when the record cannot be stored. The refresh in `pg-disk-hygiene` ends at that run's five-minute pass deadline.

## Call paths

`host_ready.cargo_target_size_gb` runs `pg-spawnd host cargo-size <path>` with a 45 s process timeout and turns a missing helper, a timeout or a failed command into `OSError` with a `disk_low:` message. A target whose last walk took 2 s or more is answered from the record, and a record 600 s old starts `pg-spawnd host cargo-size-record` detached. Otherwise the target is walked. A quick walk rewrites a record once it is 60 s old. At the limit the record answers, or without one the command fails with `disk_low: cargo target size of <path> is not measured yet; a background measurement is running`, which queues a native writer. When another walk holds the measurement lock, a record answers at once. The recorder waits up to 11 s for that lock, so an abandoned caller does not cost it its turn. `pg-disk-hygiene` calls `record_shared` after its report is written.

## Reuse

`cargo_cache::try_exclusive_lease`, `cargo_cache::try_shared_lease`, `cargo_cache::shared_cache_roots`, `cargo_build_target::inventory`, `cargo_pool::try_pool_slots` and `run::record_io::atomic_write_private_in_existing_dir`.

## Tests

`cargo test -p pg-worker-core --lib cargo_size` covers allocation counting, a directory that vanishes mid-walk, a reading that never returns with and without a record, a stored reading under the exclusive lease, the 2 s, 600 s and 60 s thresholds, a replaced target, a walk already running, a record that cannot be stored, the hygiene time limit, pool slots and an unreadable cache. `the_size_command_answers_within_ten_seconds` in `rust/pg-spawnd/tests/host_tools.rs` runs the built `pg-spawnd` against a target whose measurement cannot start.

## Non-goals

Choosing what to delete, the pool trim walk after admission, the duration of a reclaim removal, and ending the supervisor process when the admission window closes. The last needs new supervisor logic in frozen Python and stays open on the item. A target that takes longer than 10 s to walk is not trimmed by the launcher; `pg-disk-hygiene` still reclaims it. An admission decision on a slow target may lag its size by one refresh.

## Acceptance

No size reading waits longer than 10 s. A slow cache is admitted from the record or queued with the named reason, and no deletion follows a stored reading. The deployed `pg-spawnd` must carry `cargo-size` before or with the Python change.
