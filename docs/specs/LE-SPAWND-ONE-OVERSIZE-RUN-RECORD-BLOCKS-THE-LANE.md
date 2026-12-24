# LE-SPAWND-ONE-OVERSIZE-RUN-RECORD-BLOCKS-THE-LANE

- plan_source. Keeper item plangraph:LE-SPAWND-ONE-OVERSIZE-RUN-RECORD-BLOCKS-THE-LANE as given in the spec brief, D-7041 D-7042 D-7047 D-7088; SHA-256 of its title line 0838c170c3fa024acdafc9d2bb76b61e68bb423dc424adb3597633887fb040bb.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 4c0d4a80cd91bdab46e9a61997336215dd1efc799f8e158a06e6f34ef47c76a3
- tree SHA-256. ad1f835b3f4cb838ab6b415dc2dc0f5e53a77f7bd1a70a4caa510f27b15e17c4
- evidence_after_deploy. On the host that was blocked, with `find STATE_DIR/runs -name record.json -size +8M` listing at least one finished run, `echo '{"prompt":"probe","card":{"item_key":"plangraph:LIVE-PROBE"}}' | pg-spawnd lane-admit --state STATE_DIR` exits 0.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A run record over the size limit is judged by its ownership fields, so it holds only the keys it names and a finished one holds none.

## Decision sources

What stands on the base: `lane_guard.rs::scan_runs` puts every record over 8 MiB into `unreadable`, and `Observed::lanes` lets an unreadable record hold every requested key.

A finished implementation with tests is commit `e678a5b26` on `origin/codex/batch-old-d783a13db`; it is not on main. Port it: `git show e678a5b26`. Its `lane_guard.rs`, `lane_guard_tests.rs` and new files apply nearly as they are; `MAX_RECORD_BYTES` and `open_record` now come from `pg_worker_core::run::record_file`, re-exported by `rust/pg-spawnd/src/record_file.rs`.

Decided:

- Read the record as a stream and keep only the ownership fields, not a prefix of the file: the large strings sort before `role` and `status`.
- One change to that commit, without which it releases keys it must hold: the release rule `sweep_runs::finished` also reads `reason`, `recovered_head` and `recovery_discarded`. The projection keeps `recovered_head` and `recovery_discarded`, and keeps `reason` only when it equals `uncommitted_edits`, at any length of the stored string and without refusing the record for it.
- A record over 512 MiB, or one whose projection fails, stays `unreadable` as today.
- One alert per record, through the existing `watchdog/outbox`, recipient `routing`, rule `oversize-record`.

## State and ownership

Run records are read, never rewritten. The alert stamp and outbox file under `STATE_DIR/watchdog` are written by `scan_runs` under a file lock.

## Call paths

- E1. `lane_guard.rs::scan_runs`: every launch admission.
- E2. `record_projection.rs::read`, reached through `record_file.rs::read_projection`.

## Reuse

The commit above; `record_keys` and `liveness` for the projected value; `atomic_write_private` and `try_lock` for the alert.

## Tests

In `rust/pg-spawnd/src/lane_guard_tests.rs`.

- X1. E1, changed. cargo target lane_guard::tests::oversized_records_only_hold_keys_when_their_ownership_requires_it. Asserts B1's admissions and refusals for a 9 MiB record that is finished, running, has survivors or has an unknown status, with one alert for it.
- X2. E2, changed. cargo target lane_guard::tests::an_oversized_record_awaiting_recovery_keeps_its_keys. Asserts B2's refusal for a 9 MiB failed record whose `reason` is `uncommitted_edits`, and admission once `recovered_head` or `recovery_discarded` is set, with the large text in another field and in `reason`.
- X3. E1, preserved. cargo target lane_guard::tests::a_broken_or_over_limit_record_holds_every_key. Asserts B3's `lane_unreadable` from the launch admission for a key that no record names: a truncated 9 MiB record, one whose retained field is over 64 KiB, and a sparse file over 512 MiB.

## Non-goals

No change to the record size limit, to what writes a record or to the status and list readers.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A finished oversized record refuses nothing, a live one refuses its own keys only, and one alert names the run and its size. | X1 |
| B2 | E2 | An oversized record that still awaits recovery keeps its keys. | X2 |
| B3 | E1 | An oversized record that cannot be projected still refuses every launch. | X3 |
