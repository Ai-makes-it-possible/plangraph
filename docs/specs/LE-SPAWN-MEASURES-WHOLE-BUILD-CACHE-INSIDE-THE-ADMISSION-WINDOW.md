# LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW

- plan_source. Supplied keeper digest for `plangraph:LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW`.
- base commit. `0e776bf89b7df417f18b92a61da7fc8b6d2a88e4`.
- card SHA-256. `d432a33d15586b7d51cd6e79df4e827d7927609cda30f0d2466285a4d2a07b6d`.
- tree SHA-256. `16718c6642cf6278f3a75ab79c96f8bad488c820c60889e60a617e8f0bf1aaa9`.
- evidence_after_deploy. On the host that showed the fault, five writer starts in a row are admitted or queued within 60 s.

## Objective

A writer start never fails because measuring the build cache takes longer than the 180 s admission window.

## Decision sources

The keeper item: on 2026-12-22 three native writer starts ended `base_admission_timeout` while admission walked a 39 GB cache on a loaded disk, and two left a supervisor alive, one holding the exclusive cache lease. D-7207 freezes Python and D-7358 bounds the changed Python lines.

## State and ownership

`rust/worker-core/src/cargo_size.rs` owns the size of a Cargo target. A finished walk is stored as `<target>.plangraph-size.json` with the target path, directory identity (device, inode, creation time), allocated bytes, time and walk duration. A record whose identity differs is ignored. The background walk holds the exclusive lock `<target>.plangraph-size.plangraph-lock`, so one walk per target runs and it never takes the cache's own lease.

## Call paths

`host_ready.cargo_target_size_gb` runs `pg-spawnd host cargo-size <path>`, which prints bytes. A target whose last walk took 2 s or more is answered from the record, and a record 600 s old starts `pg-spawnd host cargo-size-record` detached. Otherwise the target is walked for at most 10 s (`PLANGRAPH_CARGO_SIZE_BUDGET_MS`). Past that the record answers, or without one the command fails with `disk_low: cargo target size of <path> is not measured yet; a background measurement is running`, which queues a native writer. `pg-disk-hygiene` calls `record_shared` after its report is written.

## Reuse

`cargo_cache::try_exclusive_lease`, `cargo_cache::shared_cache_roots`, `cargo_build_target::inventory`, `cargo_pool::try_pool_slots` and `run::record_io::atomic_write_private_in_existing_dir`.

## Tests

`cargo test -p pg-worker-core --lib cargo_size` covers hard links, links, sparse files, a missing target, a walk past its budget with and without a record, an old record, a replaced target, a walk already running, pool slots and an unreadable cache. `admission_never_waits_for_a_slow_cargo_cache` in `rust/pg-spawnd/tests/host_tools.rs` drives the admission function of the launcher over the built command.

## Non-goals

Choosing what to delete, the pool trim walk after admission, the duration of a reclaim removal, and ending the supervisor process when the admission window closes. The last needs new supervisor logic in frozen Python and stays open on the item. A cap decision on a slow target may lag its size by one refresh.

## Acceptance

No size measurement in admission waits longer than its budget. A slow cache is admitted from the record or queued with the named reason. The deployed `pg-spawnd` must carry `cargo-size` before or with the Python change.
