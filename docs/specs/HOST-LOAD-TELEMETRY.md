# HOST-LOAD-TELEMETRY

- plan_source. `plangraph:HOST-LOAD-TELEMETRY`, plan A13 and the owner order of 2026-12-23 15:24 UTC. SHA-256 f4b7035d3b8aae3808caa5d25f058c22ce013ae5ca43b6c4c6603ffb49424d8d (item block of the spec brief).
- base commit. bc0c7420cd99b5f9847ee1acc5cfccf467936f16
- card SHA-256. fe1f02494a41fe00396018f821b9c7d1805d00ccbc7598098d58971511c27ebc
- tree SHA-256. 786ad25ef81c9ad3587ca6c1f5b5448f5d2361701b0457879f37b3b20c0b086b
- evidence_after_deploy. 24 h of build rows from each of the three registered Linux writer computers equal in number to the builds of each computer's queue log; one alarm after a deliberate slow-down in a check clone.

## Dispatch prerequisites

- Item plangraph:FLEET-ROLES-RESPAWN-AFTER-BOOT-OR-DAEMON-STOP
- Held at dispatch false

## Objective

Every build leaves a row, the Keeper computer shows and judges those rows, and no check of oversight reads "good" from data it did not get.

## Decision sources

The item above closes with commit `95c4dfb1f03c732024fa5bf297aeb9946b2f64ef`, which holds the first implementation of this item and is not on the base.

Exists on the base:

- Cargo telemetry: `rust/worker-core/src/cargo_pool_telemetry.rs:9` (`LockWaitSample`), `:41` (`record_lock_wait`). Its one caller in the repository is a fast-check step (`rust/plangraph-cli/src/fast_check_target.rs:356`). Other builds leave no row unless a host's own wrapper appends one.
- A missing log reads as no builds (`cargo_pool_telemetry.rs:67`), so `cargo.queue` reports nothing (`oversight/checks/cargo_queue.rs:81`).
- Check rows, evaluators and inbox: `oversight/checks.toml`, `oversight/checks/mod.rs:114` (`Observation`), `oversight/inbox.rs:166` (`Inbox::list`).
- Keeper store of stored rows: `rust/plangraph-cli/src/throughput/database.rs:6` (`Db`, the THROUGHPUT-TELEMETRY landing database).

Exists on `95c4dfb1f`, kept as it is: `pg_worker_core::host_load` (counters, rates, program groups, unit restarts, `host-load.toml`), `pg-spawnd host-load`, `fast_check_fleet_load.rs::registry_load`, check `host.load` (300 s, keeper) and its read-only forced run. Its tests `checks/host_load_tests.rs` and `worker-core/tests/host_load.rs` already replay the done case (two computers, build burst, 20 starts per second, restarting unit, missing counter, counter reset). That commit carries `Plan-Item:` for this key; this spec is what remains, so the item stays open.

New: decisions D1 to D9.

- D1. One recorder, in `cargo_pool_telemetry.rs`, writes one row per `cargo build|check|clippy|test|nextest|run|rustdoc`. Doors: `pg-spawnd` started under the name `cargo` (it runs the next `cargo` on PATH), `pg-spawnd build-record [--wait-ms N] -- CARGO ARGS` for a script, and `record_build` for a caller that already measures (fast checks). Other verbs pass through. A recorder fault never changes the arguments, output or exit status of the build.
- D2. Outermost recorder wins. It sets `PG_BUILD_ROW_HELD=1` and `PG_BUILD_WAIT_FILE` for its child. An inner recorder writes no row. A host's own cargo wrapper follows the same contract: outermost, it runs its real cargo through `build-record` with its queue wait; under `PG_BUILD_ROW_HELD` it writes no row and puts its queue wait in ms into the wait file. Editing those host scripts is a live step, not part of this change.
- D3. Row: id, run (`PG_WRITER_RUN_ID`, else `PG_FAST_CHECK_RUN_ID`, else `none`), mode (`writer`, or `suite` set by `rust_build.rs::configure_suite`, or `release`), class (verb, profile and `-p` names, else `workspace`), start, end, compile_ms (to Cargo's `Finished` line, waits taken off), wait_ms (queue plus Cargo lock wait), incremental, cache hits and misses, repeated, exit status, ci. No other argument, path or environment value.
- D4. Incremental is measured, not read from settings: `on` when the target's `incremental/` got a new entry during the build, `off` when workspace crates compiled and it got none, else `unknown`. `repeated` means the target already held a mark of a successful build of this class. Cache numbers are the compiler cache server's counter change; a reader treats them as unknown when another row of that computer overlaps.
- D5. Rows travel with the current host sample: `pg-spawnd host-load --builds-since SEQ` adds at most 2000 rows with a row number above SEQ, lowest number first, the cache server counters, the number of running `rustc` processes and the number of builds still open. The Keeper's Python host-sample route is not used: `store_host_samples.py::validate` takes a fixed numeric set and Python is frozen (D-7207).
- D6. Alarms have one home, new check `builds.health` (keeper, 300 s), per computer over the last hour: `slow` (median compile_ms of successful repeated rows over 60 s, with the cause: incremental off, else low hit rate, else median wait over median compile, else the class with the most compile time); `waiting` (summed wait over summed compile); `incremental` (a `writer` row outside CI that is `off`; suite and release builds turn it off on purpose); `cache` (hit rate under the floor). The floor is the 10th percentile of the computer's hourly rates over its first 7 days of data, EXPERIMENT: no alarm before; keep if the second week gives under one alarm a day, else use the 5th. The `total > build` clause leaves `cargo.queue`.
- D7. `Observation` gains `measured`: `At(time of the newest source record)`, `NotHere(reason)` or `Missing(reason)`. The field has no default, so the compiler finds every evaluator. `Missing` makes the pass blind and incomplete, and the runner already raises its `oversight.blind` finding for a blind check: that is the alarm. A sampled source (rows, counters, snapshots, registry) that is absent is `Missing`. The two event logs (push refusals, check-queue waits) are read as empty only while their state folder exists. Known silent cases to turn into `Missing`: `cargo_pool_telemetry.rs:67` and `checks/cargo_cache.rs:48`, both only on a computer whose registry role takes writers (elsewhere `NotHere`), `checks/feeder_notice.rs:12`, `checks/writer_balance.rs:27`. `checks/run_priority.rs:16` and `:253` are `NotHere`. In `builds.health`, `rustc` seen in the hour with no row ended and no build open is `Missing`.
- D8. Table: each `checks.toml` row gains `components` and optional `owner` (default the first of `to`). The fifteen component names are fixed in Rust. A component without a check, or a row without a reading, with a blind last pass or a reading older than three periods (at least 900 s) is red. New check `components.table` (keeper, 900 s) joins the keeper's readings with `oversight components --json --local` of each computer, adds the last 24 h of medians and p90, writes `components.json` in the oversight state folder and warns once per check with no or an old reading. A computer is judged only on rows with a `period` over 0 whose `hosts` apply to its roles (`Check::applies`), and the table does not judge itself; so `oversight.blind` (period 0, never run by itself) raises none.
- D9. An open finding without an ack, 3600 s after it opened, is listed for role `overseer` with `owner=<role of its check>`.

`components` values: feeder (`feeder.*`, `hold.unowned`), spawner (`writer.early-end`, `run.priority`, `runs.failure-reasons`), reviews (`writer.review-hold`), placement (`alpha.intake`), builds (`cargo.queue`, `builds.health`), cache (`cargo.cache`, `builds.health`), sandbox and release sync (filled by PIPELINE-PRODUCTION-CHECK-EVERY-HOUR), Keeper (`keeper.*`), CI (`ci.*`, `integration.unproven`, `landing.ci-per-item`), merge queue (`pr.ready`), disk (`disk.*`), memory (`host.memory`), sessions (`session.*`, `bus.*`), quota (`quota.runway`).

## State and ownership

- Rows: `<state>/build-rows/<day>.jsonl`, appended by the recorder, private, days older than 8 removed by it (7-day floor window plus one). The recorder numbers each row and appends it under one store lock, which the read of D5 also takes; the number is the larger of the last one plus one and the time in microseconds, so it keeps rising, also after the store is emptied. The last assigned number and a random store id are kept in `<state>/build-rows/last.json`, written under the same lock before the row is appended and never removed by the row cleanup; a store created anew gets a new store id, which `host-load --builds-since` returns, and the Keeper keeps it with its cursor and reads from 0 when it differs. `open/<id>` is held under a file lock while a build runs; an unlocked one is removed on read, so a killed build leaves nothing open. `cargo-pool-lock-waits.jsonl` is still read while an old wrapper appends to it.
- The writer sandbox and a review seat get `build-rows/` as a writable root wherever they get a writable Cargo target (`native_writer_sandbox.rs:102`, `review_cargo.rs`). Rows are telemetry; no gate reads them as authority.
- `throughput/builds.rs` owns tables `build_row` (key computer, store id, id) and `host_load_sample` (key computer, time) in the landing database, 90 days kept (about 360,000 rows at 4,014 builds a day). The computer is the registry id the Keeper read from. The cursor is kept beside the store id it was read under: it is the highest row number committed under that id, written in the same transaction as the rows it covers, and starts at 0 for a new id; a page whose write fails is read again (row numbers under a new id count as new rows, also when an earlier store used them), so a row appended later is always behind it, whatever its end time or id; a repeated row is ignored. A forced `host.load` writes nothing.
- Release publication (`host_sync_release/build.rs::publish`) links `cargo` to `pg-spawnd` in the managed bin folder only when no `cargo` is there; an existing wrapper stays.

## Call paths

- E1. A `cargo` call through the applet or `pg-spawnd build-record`.
- E2. In-process builds: fast-check step, release build (`host_sync_release/build.rs:64`), native writer turn and lints (`native_writer_host.rs:191`: rows folder writable, applet first on PATH).
- E3. `plangraph oversight run --due` on the keeper computer: `host.load`, `builds.health`, `components.table` and every other check.
- E4. `plangraph throughput report` (new key `builds`: count, median and p90 of compile and wait, hit rate, per computer and UTC hour, 7 days) and `plangraph oversight components --json [--local]`: with `--local` this computer's readings, else the stored `components.json`; neither measures or calls another computer.
- E5. `plangraph oversight inbox`, local and collected.
- E6. `plangraph live-page publish` (`live_page/web.rs::data`, run by `plangraph-render.service` on the keeper computer) publishes the stored `components.json` as `health.json`: table rows, medians and p90, already worded and flagged red; the Now page only lists them. It needs no other unit or timer to run first. A table older than 45 minutes is published with every row red, an absent one as one red row.

## Reuse

Extend `cargo_pool_telemetry.rs`, `host_load`, `registry_load`, `throughput::database::Db`, `run_checks`, `Inbox::list` and `collect::remote_command`. No second sampler, store, inbox or Python code. The interface edit is inside existing files of `ui/src` (no new source file). THROUGHPUT-TELEMETRY owns the database and report that are extended. IMPROVE-SURFACE-TABLE is not built; `components --json` carries `schema: 1` so its report can take it as telemetry coverage.

## Slices and tests

One batch with PIPELINE-PRODUCTION-CHECK-EVERY-HOUR: H1 to H6 here, then S1 to S5 there, in that order. Shared files: `checks/mod.rs`, `checks.toml`, `oversight/mod.rs`, `pg-spawnd/src/main.rs`, `native_writer_host.rs`. Each slice ends with its tests, all failing on the base plus `95c4dfb1f`. A file may hold 1000 lines (`tools/check_file_size.py`) and `fast_check_target.rs` has 998: its row recording moves into `fast_check_rows.rs`.

- Slice H1, recorder and every build path (D1 to D4): X1 to X6.
- Slice H2, rows to the Keeper and history (D5): X7, X8.
- Slice H3, build alarms (D6): X9 to X14.
- Slice H4, no data is blind (D7): X15, X16.
- Slice H5, component table and page (D8): X17 to X19, and a case in `ui/src/data/data.test.ts`.
- Slice H6, unowned alarms (D9): X20.

- X1. E1, changed. cargo target build_record::a_cargo_call_through_the_applet_writes_one_row. Asserts B1's row fields, passed-through output and exit status, with a fake next `cargo`.
- X2. E1, changed. cargo target build_record::a_nested_recorder_writes_no_row_and_passes_its_wait_up. Asserts B1's one row with the inner queue wait.
- X3. E1, changed. cargo target build_record::an_unwritable_store_leaves_the_build_unchanged. Asserts B1's unchanged build.
- X4. E2, changed. cargo target plangraph-cli::fast_checks::target::tests::a_fast_check_step_writes_one_suite_row. Asserts B1's suite row.
- X5. E2, changed. cargo target plangraph-cli::host_sync::release::build::tests::a_release_build_writes_one_release_row. Asserts B1's release row and that an existing `cargo` is not replaced.
- X6. E2, changed. cargo target pg-spawnd::native_writer_host::sandbox_tests::the_rows_folder_is_writable_and_cargo_is_recorded. Asserts B1's writer path.
- X7. E3, changed. cargo target plangraph-cli::oversight::checks::host_load::tests::rows_reach_the_store_once_across_overlapping_reads. Asserts B2's stored rows, once each: after a full page the next read returns the rows behind it, among them one appended meanwhile with the same end time as the page's last row and a smaller id. One case recreates the store while the Keeper keeps its old rows, with lower row numbers of which at least one equals a stored one: the following reads import every new row once and the rows of both stores remain, each once. One case lets the database write of a page fail: the next read returns the same page.
- X8. E4, changed. cargo target throughput::report_shows_median_and_p90_per_computer_and_hour. Asserts B2's history.
- X9. E3, changed. cargo target plangraph-cli::oversight::checks::builds::tests::a_slow_median_raises_one_alarm_with_its_cause. Asserts B3's `slow`.
- X10. E3, changed. cargo target plangraph-cli::oversight::checks::builds::tests::incremental_off_outside_ci_raises_one_and_suite_rows_none. Asserts B3's `incremental`.
- X11. E3, changed. cargo target plangraph-cli::oversight::checks::builds::tests::a_hit_rate_under_the_first_week_floor_raises_one. Asserts B3's `cache`.
- X12. E3, changed. cargo target plangraph-cli::oversight::checks::builds::tests::waiting_longer_than_compiling_raises_one. Asserts B3's `waiting`.
- X13. E3, changed. cargo target plangraph-cli::oversight::checks::builds::tests::a_silent_hour_with_compilers_running_is_blind. Asserts B3's one blind alarm; an open build keeps it quiet.
- X14. E3, changed. cargo target plangraph-cli::oversight::checks::builds::tests::a_missing_store_is_blind_and_a_healthy_hour_raises_none. Asserts B3's two ends.
- X15. E3, changed. cargo target plangraph-cli::oversight::runner::tests::a_check_that_read_nothing_is_blind. Asserts B4's blind pass, which clears no finding.
- X16. E3, changed. cargo target plangraph-cli::oversight::runner::tests::each_named_missing_source_is_blind. Asserts B4's cases of D7.
- X17. E3, changed. cargo target plangraph-cli::oversight::checks::components::tests::every_component_has_a_row_and_none_or_old_is_red. Asserts B5's table, the stored `components.json`, and no alarm for `oversight.blind` or a check that does not apply to a computer.
- X18. E4, changed. cargo target oversight::the_components_command_prints_local_readings_and_the_stored_table. Asserts B5's two outputs.
- X19. E6, changed. cargo target plangraph-cli::live_page::web::tests::health_json_is_published_and_red_when_old. Asserts B5's published file with no other unit run, red when old or absent.
- X20. E5, changed. cargo target plangraph-cli::oversight::inbox::tests::an_alarm_nobody_took_for_an_hour_reaches_the_overseer_with_its_owner. Asserts B6's listing.

## Non-goals

No Windows collector, security or Sysmon events, one-minute timer, paged host log or replay command: the new item text asks for none, and a Windows computer reports its counters unavailable. No change to placement, admission, the build queue, cargo settings or the Python Keeper. No new auditing or process contents.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 E2 | Every build writes exactly one row, however it was started, and the build behaves as without it. | X1 X2 X3 X4 X5 X6 |
| B2 | E3 E4 | Rows reach the Keeper computer once; median and p90 show per computer and hour. | X7 X8 |
| B3 | E3 | Slow median, waiting, incremental off, low hit rate, silent hour and missing store each raise one alarm; a healthy hour none. | X9 X10 X11 X12 X13 X14 |
| B4 | E3 | A check that read no data is blind, never good. | X15 X16 |
| B5 | E3 E4 E6 | Every component has a row with check, last reading, threshold and owner, red when absent or old, on the plan page. | X17 X18 X19 |
| B6 | E5 | An alarm nobody took in 60 minutes is in the overseer's list with its owner. | X20 |

The card's `check_cmd`, which runs `npm --prefix ui test`, and `npm --prefix ui run from-clean` pass. Live: `evidence_after_deploy`. Closing needs the proof lines of PIPELINE decision 11 (build and sandbox areas change here).
