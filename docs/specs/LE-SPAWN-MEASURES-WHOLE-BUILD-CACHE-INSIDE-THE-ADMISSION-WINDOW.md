# LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW

- plan_source. Supplied keeper digest for `plangraph:LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW`.
- base commit. `0e776bf89b7df417f18b92a61da7fc8b6d2a88e4`.
- card SHA-256. `a4d1e32474f440836b37e3a2fdcfa785bdd10e6901d424401c74d72fa0974d4d`.
- tree SHA-256. `b42c7ada486de4b529a06b0914b4c6adf7f3ac1a25db2424cc10e99ab0929e9a`.
- evidence_after_deploy. On the host that showed the fault, five writer starts in a row are admitted or queued within 60 s.

## Objective

A writer start never fails because measuring the build cache takes longer than the 180 s admission window.

## Decision sources

The keeper item: on 2026-12-22 three native writer starts ended `base_admission_timeout` while admission walked a 39 GB cache on a loaded disk, and two left a supervisor alive, one holding the exclusive cache lease. D-7207 freezes Python and D-7358 bounds the changed Python lines.

## State and ownership

`rust/worker-core/src/cargo_size.rs` owns the size of a Cargo target and the one traversal that `disk_watermark::allocated` shares. A measurement is stored in the account's state folder as `cargo-size/<SHA-256 of the canonical target path>.json` with the directory identity (device, inode, creation time), the bytes and the time, replaced atomically. Nothing is stored next to the cache. A record of another directory, one that cannot be read and one older than an hour count as no measurement.

A measurement started earlier never replaces one started later. Three steps store it, none of them a probe:

- the disk hygiene pass, for every Cargo target it measures for its watermark sample (allocated blocks);
- the post-run and pre-push reclaim of an admitted target, what it measured less what it removed (file lengths, private run targets left out);
- the walk a trim or deletion makes under its lease (allocated blocks).

### Size reading contract

1. A probe never walks, starts no process and does not wait for one. It answers the stored reading and writes its age in seconds on stderr.
2. No measurement. The command answers 0 bytes and names the target unmeasured on stderr. The disk floor alone decides such a start, and the runtime monitor lets the run continue.
3. Trim and deletion. A stored measurement never decides a deletion. While the target's own lease `<target>.plangraph-lock` is held exclusively (the only state in which a target is trimmed or deleted), only a walk made during this call answers; without one nothing is deleted. A result that cannot be stored is logged and still answers.
4. Time limit. Every answer comes within 10 s: the whole reading, from the canonicalization of the target and the opening of its lease file on, runs on a thread that is given up.
5. Callers. A missing, slow or failing helper is a `disk_low:` refusal at admission, the runtime disk monitor and the pre-push trim.
6. Admission order is unchanged from the base commit: the caps on the readings, then the disk floor with at most one low-space cleanup and one probe after it.

## Call paths

`host_ready.cargo_target_size_gb` runs `pg-spawnd host cargo-size <path>` with a 45 s process timeout and turns a missing helper, a timeout or a failed command into `OSError` with a `disk_low:` message. The command writes a refusal on stdout, where the launcher takes it, and on stderr, which the launcher passes through to the start's log. Each walk under a trim lease writes its seconds on stderr.

A walk inside a call is made only while the target's lease is held exclusively: the pre-push trim, the reclaim of an over-cap target (also the one admission runs before a start) and the removal of an idle legacy cache or pool slot. A reading of a target that another process is trimming takes the same walk, because the command sees only the lease.

## Reuse

`cargo_cache::try_shared_lease`, `cleanup_policy::site_state`, `shared_target::cargo_output` and `run::record_io::atomic_write_private`.

## Tests

`cargo test -p pg-worker-core --lib cargo_size` covers allocation counting, a directory that vanishes mid-walk, a stored measurement with its age, the one hour limit, the order of two measurements, a missing and an unreadable record, a replaced target, the walk under the exclusive lease (answers, never ends, fails, cannot be stored), the hygiene pass storing a target and its pool slot, and an unreadable cache. The post-run cap test checks the measurement that step stores. `cargo test -p pg-worker-core --lib worktree::disk::tests` drives the caps of the primary and an extra cache, one cleanup and the alarm below the disk floor, and the runtime monitor over writers. `a_probe_reads_the_stored_size_and_only_a_trim_lease_walks` in `rust/pg-spawnd/tests/host_tools.rs` runs the built `pg-spawnd`.

## Non-goals

Choosing what to delete, the pool trim walk after admission, the duration of a reclaim removal, and ending the supervisor process when the admission window closes. The last needs new supervisor logic in frozen Python and stays open on the item. A target that takes longer than 10 s to walk is not trimmed by the launcher; `pg-disk-hygiene` still reclaims it. An admission or monitor decision lags the size of a target by the age of its measurement: a running writer is held to the cap only once a hygiene pass or a reclaim has stored the growth, while the 2 GiB free-space stop stays live.

## Acceptance

No start walks a Cargo target unless it has to trim it. A start without a measurement is decided by the disk floor and its log says so, and no deletion follows a stored reading. The deployed `pg-spawnd` must carry `cargo-size` before or with the Python change.
