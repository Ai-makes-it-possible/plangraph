# LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW

- plan_source. Supplied keeper digest for `plangraph:LE-SPAWN-MEASURES-WHOLE-BUILD-CACHE-INSIDE-THE-ADMISSION-WINDOW`.
- base commit. `0e776bf89b7df417f18b92a61da7fc8b6d2a88e4`.
- card SHA-256. `dfce047420ddb811a23dd2715e6a12c307c7171d5242d6564b35914195574192`.
- tree SHA-256. `baf67e3b923530d00c0f71e7a66438af4cd9c9f33246b1e72a0f9463a3529b68`.
- evidence_after_deploy. On the host that showed the fault, five writer starts in a row are admitted or queued within 60 s.

## Objective

A writer start never fails because measuring the build cache takes longer than the 180 s admission window.

## Decision sources

The keeper item: on 2026-12-22 three native writer starts ended `base_admission_timeout` while admission walked a 39 GB cache on a loaded disk, and two left a supervisor alive, one holding the exclusive cache lease. D-7207 freezes Python and D-7358 bounds the changed Python lines.

## State and ownership

`rust/worker-core/src/cargo_size.rs` owns the size of a Cargo target and the one traversal that `disk_watermark::allocated` shares. The record of a target is `cargo-size/<SHA-256 of the canonical target path>.json` in the account's state folder, replaced atomically: the time of the last announced deletion and, since then, at most one measurement with the directory identity (device, inode, creation time), the allocated bytes and the start of its walk. Times are in nanoseconds. Nothing is stored next to the cache.

- One writer of sizes: the periodic disk hygiene pass, for every shared cache the configuration names and its pool slots, with or without a Cargo marker. A marker decides only what may be deleted. A step after a run and a reclaim store no size. A pass holds one measurement lock from its first walk to its last publication, samples the watermark and growth first and stores sizes last, and nothing is published after its deadline (the budget of a record write is asked before it starts and directly before the rename); a second pass that finds the lock held measures nothing and says so.
- Reset. A step about to delete in a target first removes the stored size and stores the time, before its first deletion and whether or not the deletion succeeds: every journaled removal (`cleanup_policy::remove`) and every walk under a trim lease. A reset that cannot be recorded stops the deletion that would follow it and reports why; a record is never removed.
- Publish. The pass notes time and directory identity before its walk and stores only if, under the short lock of the record that resets take too, no reset is as new as that time and the directory still has that identity.

### Size reading contract

1. A probe only reads: it never walks, starts no process and waits for none. It answers the stored measurement and writes its age in seconds on stderr.
2. No record, a record of another identity or one older than an hour. The command answers 0 bytes and names the target unmeasured on stderr. The disk floor alone decides such a start, and the runtime monitor lets the run continue.
3. Trim and deletion. A stored measurement never decides a deletion. While the target's own lease `<target>.plangraph-lock` is held exclusively (the only state in which a target is trimmed or deleted), only a walk made during this call answers, and it is not stored. The walk precedes the deletion of the target; a walk that fails leaves the target.
4. Time limit. Every answer comes within 10 s: the whole reading, from the canonicalization of the target and the opening of its lease file on, runs on a thread that is given up.
5. Callers. A missing, slow or failing helper is a `disk_low:` refusal at admission, the runtime disk monitor and the pre-push trim.
6. Admission order is unchanged from the base commit: the caps on the readings, then the disk floor with at most one low-space cleanup and one probe after it.

## Call paths

`host_ready.cargo_target_size_gb` runs `pg-spawnd host cargo-size <path>` with a 45 s process timeout and turns a missing helper, a timeout or a failed command into `OSError` with a `disk_low:` message. The command writes a refusal on stdout, where the launcher takes it, and on stderr, which the launcher passes through to the start's log. Each walk under a trim lease writes its seconds on stderr.

A walk inside a call is made only while the target's lease is held exclusively: the pre-push trim, the reclaim of an over-cap target (also the one admission runs before a start) and the removal of an idle legacy cache or pool slot. A reading of a target that another process is trimming takes the same walk, because the command sees only the lease.

As on the base commit, the reclaim prunes old `cli-tests` and `policy-bin` builds, which needs no size, before the walk, and the floor cleanup removes a shared cache without reading it. These two Python deletions write no reset of their own: the walk that follows the prunes resets, and a removed directory no longer has the stored identity.

## Reuse

`cargo_cache::try_shared_lease` and `try_exclusive_lease`, `cleanup_policy::site_state`, `cargo_pool::existing_pool_slots` and `run::record_io::atomic_write_private`.

## Tests

`cargo test -p pg-worker-core --lib cargo_size` covers allocation counting, a directory that vanishes mid-walk, a stored measurement with its age, the one hour limit, a publish overtaken by a deletion or a replaced directory, the reset of a journaled removal and its refusal, a second and a late pass, a replaced target, the walk under the exclusive lease (answers and resets, never ends, fails), the hygiene pass storing a markerless target and its pool slot but no scratch directory, and an unreadable cache. `cargo test -p pg-worker-core --lib worktree::disk::tests` drives the caps of the primary and an extra cache and the runtime monitor over writers. `a_probe_reads_the_stored_size_and_only_a_trim_lease_walks` in `rust/pg-spawnd/tests/host_tools.rs` runs the built `pg-spawnd`.

## Non-goals

Choosing what to delete, the pool trim walk after admission, the duration of a reclaim removal, and ending the supervisor process when the admission window closes. The last needs new supervisor logic in frozen Python and stays open on the item. A target that takes longer than 10 s to walk is not trimmed by the launcher; `pg-disk-hygiene` still reclaims it. An admission or monitor decision lags the size of a target by the age of its measurement, and after a deletion the target counts as unmeasured until the next hygiene pass: a running writer is held to the cap only once a pass has stored the growth, while the 2 GiB free-space stop stays live. A pass that starts while a deletion is still running can store what it sees then; the next walk under the lease corrects it.

## Acceptance

No start walks a Cargo target unless it has to trim it. A start without a measurement is decided by the disk floor and its log says so, and no deletion follows a stored reading. The deployed `pg-spawnd` must carry `cargo-size` before or with the Python change.
