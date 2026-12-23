# PIPELINE-PRODUCTION-CHECK-EVERY-HOUR

- plan_source. `plangraph:PIPELINE-PRODUCTION-CHECK-EVERY-HOUR`, owner orders of 2026-12-23 13:10 and 14:57 UTC (D-7729). SHA-256 645ac0ce818a1d70eb6213a61e28843968ff09384808c0511cbd90ac805d9058 (item block of the spec brief).
- base commit. bc0c7420cd99b5f9847ee1acc5cfccf467936f16
- card SHA-256. a4a6bb14032076488560f2b932d38dab5495186555438517f074da71f9e1b67b
- tree SHA-256. 608d5f23aef1c1da8bd20f514fbf6d3a3bf4c21c8f3b383c444a5ccf22aa7c7f
- evidence_after_deploy. One result per writer computer for 24 consecutive hours and one with trigger `release`, read with `plangraph oversight pipeline show --json`; a passing build proof on each of the three registered Linux writer computers; one alarm after incremental is switched off for one probe of a check clone.

## Dispatch prerequisites

- Item plangraph:FLEET-ROLES-RESPAWN-AFTER-BOOT-OR-DAEMON-STOP
- Held at dispatch false

## Objective

A program checks every hour, and after each release, that feeder, spawner, balancing, run records, release sync and the build path work on every writer computer, and no build or pipeline change closes without a measured proof.

## Decision sources

What exists at the base:

- Oversight runner, registry and inbox: `oversight/runner.rs::run_checks`, `oversight/checks/mod.rs::CHECK_IDS`, `oversight/checks.toml`. A check has 30 seconds (`oversight/mod.rs:37`), too little for a run.
- The production writer: the feeder's card has `run_kind: native-codex` (`feeder/mod.rs:275`), which `pg-spawnd/src/spawn.rs:297-301` sends to `placement.rs::native_spawn`. A native run works in `runs/<run-id>/worktree` and then runs gates and review (`docs/native-codex-writer.md`).
- The feeder dry tick: `plangraph feed --once --dry-run --live-facts` (`feeder/runtime/command.rs::options`) prints one JSON row with `would_start`, `first_refused` and `placement` (`feeder/runtime/placement_record.rs::evaluate`). The shipped `pg-feeder.service` is dry only.
- Spawn: `spawn.rs::spawn`; `PG_SPAWND_ADAPTER` replaces the adapter in tests (`adapter.rs::command`). A named `host` is refused while placement is on (`spawn.rs:69-77`).
- Remote reads over the host registry: `oversight/collect.rs::targets`, `::remote_command`. Incidents with a once-only marker: `oversight/checks/run_failures.rs::deliver`.
- A failed release step opens a finding per revision and step (`host_sync_release/rollout.rs::finding`); failures in a row are not counted.
- The writer's command, environment and sandbox: `native_writer_host.rs:191-236`, `worker-core/src/host_readiness_native.rs:65` (`codex sandbox`).
- Close and deploy gate: `src/plangraph/keeper/store_close.py:498` (`_deploy_pending`, called at `store_waiver.py:536` and `:650`); Rust policy verbs: `rust/plangraph-cli/src/keeper_policy.rs:91`. No proof line, build proof or build-path list exists.
- HARNESS-HEALTH-CHECKED-ON-EVERY-HOST is specified, not built; it checks harnesses, not a whole run.

From HOST-LOAD-TELEMETRY in this batch: build rows, check `builds.health`, `Observation::measured`, `components` and `owner` per check row.

Decisions:

1. Every writer computer produces facts; only the keeper computer judges them. A dead computer then still alarms, and one place opens incidents.
2. Judged subjects, `<computer>:<subject>`, repair owner in brackets:
   - `feeder` [routing]: passes when the dry row names at least one item and a computer (`would_start`, or `first_refused` with `placement.winner` or `host`), or says `no_eligible_item`, `tick_budget` or `non_writer_host`. An `error` row, or one `feeder/shadow.rs` classes unavailable, fails.
   - `spawn` [attended-impl]: passes when the smoke result is `ok`.
   - `balance` [routing]: fails when the row holds no evaluated placement, or an evaluated one without a `winner`; the signal carries `reason` and the refusals. With a winner, it fails when another candidate without a refusal, of the winner's tier, has `load_per_core` more than 0.25 below the winner's and a strictly higher chooser score (smallest of its CPU, memory and disk factors, `admission/decide.rs:240-244`). An equal score passes, since the tie order decides. The CPU factor is headroom on projected load (`:191-192`), so lower measured load alone never fails. A winner kept because it was the last one (`:322-330`) passes. The chooser returns per candidate tier, score and factors and whether the winner was kept (`ledger.rs` fills none for a reused reservation), and `placement_record.rs::evaluate` records them.
   - `records` [attended-impl]: passes when the smoke output carries the `unrecorded` list and it is empty.
   - `release` [attended-impl]: fails when the sync streak is at least 2, or the installed revision differs from main and that main tip is older than 2 hours. One signal names computer, reason, installed and wanted revision.
   - `build-proof` [attended-impl]: passes when the latest proof is `pass`, younger than 26 hours and of the path hash the computer has now (decision 8), so no proof of an earlier release or build path passes.
   - `build-path` [attended-impl]: passes when no file of the build path is unlisted, changed or expired.
3. A result older than 2 hours, or an unreachable computer, fails all but `release` with `no hourly result`, and the check's `measured` is `Missing`.
4. An incident is due when a subject has failed for 3600 seconds. The check keeps `failing_since` per subject and clears it on a pass. Marker: `Pipeline failure <computer> <subject> since <time>:`; a second run finds it and writes nothing.
5. The check period is 900 seconds. The probe runs hourly.
6. The smoke run is the production writer path, routed like any writer run (no `leg`). Its card has the feeder's shape without `item_key`: `run_kind: native-codex`, `repo` (the throwaway clone), `files`, `estimate_tokens`, `base_ref: refs/heads/main`, a `review_dir` below `pipeline/`, no `push_ref`, no `host`; the throwaway repository is on no public allowlist, so the run cannot move away. Judged: started, committed, ended. Gates, review and exit code are reported, not judged. Cost: about 24 writer runs per writer computer and day plus one per release, subscription quota, not money.
7. Build proof, new verb `pg-spawnd build-proof --json`. It clones the registered checkout to `runs/run-buildproof-<time>/worktree` (a writer's path, so a host wrapper treats it as one), and runs `cargo build -v --manifest-path rust/Cargo.toml -p pg-worker-core` (the only workspace manifest) twice inside `codex sandbox`, with the environment, PATH and sandbox arguments the native writer gets (moved out of `native_writer_host.rs::writer_command`, a file of 959 of the 1000 allowed lines, into `native_writer_env.rs`), adding a constant to one source file between. Judged from what ran, never from settings; cause names: `build_failed`; `no_incremental_flag` (the changed crate's `Running` rustc line lacks `-C incremental=`); `no_incremental_data` (that folder got no entry during build two); `cold_folder` (build two compiled a crate from outside the workspace); `cache_hidden` (a cache is configured, build one compiled a crate from outside the workspace and the cache server counted neither hit nor miss; another build can mask this, never fake it); `slow` (Cargo's `Finished` time of build two is 30 s or more). Queue wait (elapsed less `Finished`) is reported apart. A pass removes the clone; the last 3 failing ones stay.
8. When: `build-proof --if-due` computes a path hash over the files of decision 9, the host profile, `rustc -vV`, the installed release revision and the writer sandbox arguments. It runs when the hash differs from the last proof, or no pass is younger than 24 hours; else it prints the last proof. A failed proof is therefore retried each hour. Each run writes `pipeline/build-proof.json` with the path hash it measured; the verb ends a proof after 7200 s as `build_failed` (EXPERIMENT: record durations 7 days, then set twice the longest). `build-proof --list` only checks the files of decision 9 and builds nothing, so a changed file or a passed `until` shows while the last proof is still reused.
9. Build-path list: `build-path.toml` in the computer's plangraph config folder, never in the repository. `[[entry]]` path, sha256, owner, reason, until. Found by the verb and required to be listed: each `cargo` on the writer PATH ahead of the toolchain proxy, the targets of `PG_REAL_CARGO` and `RUSTC_WRAPPER`, `.cargo/config*` of the home and the checkout's parents, `rust-build.env`, `cargo-target-cap-gb`. The release's own applet link, the toolchain proxy and the pinned compiler cache binary are exempt. Entries may name further files (relay, sandbox scripts), hashed the same way. Optional `[proof]` `clone_root` and `env` describe the writer path of a computer whose writers build elsewhere or through a relay. A date past `until` is expired.
10. Hourly compile alarm: `builds.health` `slow` of HOST-LOAD-TELEMETRY D6, from build rows, not from a host's own queue log. Nothing more is built for it.
11. Proof line: item, computer, time, measured revision, the areas the measurement covers, before, after, command, stored by `plangraph oversight proof add` (one `--area` per covered area, at least one, unknown names refused) in `proofs.jsonl` of the keeper computer. `configuration/proof_paths.toml` (embedded) maps the areas build, sandbox, queue, cache, feeder, spawner and cleaner to source paths. `keeper-policy proof-pending` gets the item, its changed paths, repo and head, and returns `proof:<area>` for each touched area while no line of this item that names this area has a measured revision that contains head (`git merge-base --is-ancestor`). Test files touch no area.
12. The gate is one line at the top of `_deploy_pending` that calls that verb and returns its list when not empty, so both closing and the deployed state refuse. No other Python changes. A failing call raises, so an unproven change never closes by fault.

## State and ownership

- `pg-spawnd pipeline-smoke --json` creates a bare origin and a clone with one commit on `main` below the spawner state folder `pipeline/`, spawns the card of decision 6 and waits at most 1800 seconds. `ok`: the run ended, its record names a final head other than the base, and that commit holds the named file. A run not ended in time is cancelled, `smoke_timeout`. After a pass it removes the run's worktree and both repositories; the last 3 failing ones stay. A second smoke waits on a lock; the 1800 seconds start once it holds it.
- The same output carries `unrecorded`: run folders and slot bindings older than 5 minutes without a readable record (`records_inventory.rs:4`, `worker-core/src/slots.rs:126`); proof folders are not runs.
- `plangraph oversight pipeline probe --trigger hourly|release` runs the dry tick (300 s), the smoke verb and `build-proof --list` as subprocesses and writes `pipeline/result.json` atomically (time, computer, trigger, installed revision, feeder row, smoke, build path). A step that dies or passes its limit is killed and recorded; the file is always written. Only then it starts `pg-pipeline-build-proof.service` with `--no-block`, so no reading waits for a build; a proof still running makes that start a no-op. `pipeline show --json` prints the result, `build-proof.json`, the path hash computed when read and the sync streak.
- `host_sync_release/sync_streak.rs` owns `sync-streak.json`: count, first failure, step, reason, installed, wanted. A failed cycle in `rollout_cli.rs:80` adds one; an activation or current release removes it; deferral and `--dry-run` change nothing.
- After an activation of a new revision (`rollout_preflight.rs:357-358`) the release starts `pg-pipeline-check-release@<revision>.service` with `--no-block`; a cycle whose release is already current (`:214`) starts nothing. A failed start is logged only.

## Call paths

- E1. `pg-spawnd pipeline-smoke --json`.
- E2. `plangraph oversight run --due` on the keeper computer, row `pipeline.production` (`hosts = ["keeper"]`, `period = 900`, `to = ["attended-impl", "routing"]`, components feeder, spawner, placement, release sync, sandbox). It reads each writer computer's `pipeline show --json` through `collect::remote_command`, in parallel, 8 seconds each.
- E3. `plangraph oversight pipeline probe`, from `pg-pipeline-check.timer` (hourly, `Persistent=true`) on every host and from the release template; a computer without writers writes a `non_writer_host` pass. Both units are `Type=oneshot` with `TimeoutStartSec=infinity`, so a probe waiting for the lock is never killed. Both take `WorkingDirectory`, `EnvironmentFile` and `KillMode=process` from `pg-feeder.service`, so the writer the smoke run started outlives the tick. `pg-pipeline-build-proof.service`, also `oneshot` with `TimeoutStartSec=infinity`, runs `build-proof --if-due` (E5) with the same first two but the default `KillMode=control-group`: stopping it ends Cargo and the sandbox, so a restart never builds beside an earlier build.
- E4. `plangraph host-sync run`.
- E5. `pg-spawnd build-proof --json [--if-due|--list]`.
- E6. Keeper close and deploy state: `_deploy_pending`, then `plangraph keeper-policy proof-pending`.
- E7. `plangraph oversight proof add|show`.

## Reuse

`run_checks`, `collect`, `spawn::spawn`, the feeder command, `records_inventory`, the native writer's environment builder, `configure_sandbox`, build rows. Move goal, marker and delivery of `run_failures.rs` into `checks/incident.rs` for both. New goal item: `plangraph:PIPELINE-PRODUCTION-FAILURES`. No second placement scorer, feeder, inbox, alarm or close gate.

## Slices and tests

Built after H1 to H6 of HOST-LOAD-TELEMETRY, in this order; shared files are named there. Slice S1 (smoke): X1 to X3, X16. Slice S2 (probe and check): X4 to X11, X15. Slice S3 (sync streak): X12 to X14. Slice S4 (build proof and list): X17 to X22. Slice S5 (proof lines): X23, X24. All fail on the base.

- X1. E1, changed. cargo target pipeline_smoke::a_committing_run_passes. Asserts B1's pass: a fake adapter records the card and commits, and a gate exit afterwards still passes.
- X2. E1, changed. cargo target pipeline_smoke::a_run_without_commit_fails_with_reason. Asserts B1's failure, and `smoke_timeout` with a cancel.
- X3. E1, changed. cargo target pipeline_smoke::a_run_folder_without_record_is_listed. Asserts B1's `unrecorded` list.
- X16. E1, changed. cargo target pipeline_smoke::a_run_that_waits_past_its_deadline_for_the_lock_completes. Asserts B1's result `ok` from the real verb with a short injected deadline, the lock held longer than it and then released.
- X4. E2, changed. cargo target oversight_pipeline::feeder_fails_on_bad_and_passes_on_good. Asserts B2's feeder subject.
- X5. E2, changed. cargo target oversight_pipeline::spawn_fails_on_bad_and_passes_on_good. Asserts B2's spawn subject.
- X6. E2, changed. cargo target oversight_pipeline::balance_fails_on_bad_and_passes_on_good. Asserts B2's balance subject. Must pass: winner load 0.60, factors CPU 0.40, memory 0.20, disk 0.50, not kept by the last-winner rule; an admitted candidate of the same tier with load 0.30, CPU 0.60, memory 0.20, disk 0.50 (equal score, no factor lower, so the old component-wise rule fails this test). Must fail: that candidate with memory 0.30; every computer refused.
- X7. E2, changed. cargo target oversight_pipeline::records_fails_on_bad_and_passes_on_good. Asserts B2's records subject: output without the list fails.
- X8. E2, changed. cargo target oversight_pipeline::release_fails_on_bad_and_passes_on_good. Asserts B2's release subject.
- X9. E2, changed. cargo target oversight_pipeline::an_hour_old_failure_opens_one_incident_with_reason_and_owner. Asserts B3's single incident over two runs with a fake Keeper.
- X10. E2, changed. cargo target oversight_pipeline::a_failing_sync_gives_one_alarm. Asserts B3's one finding from a streak of 2.
- X11. E3, changed. cargo target oversight_pipeline::probe_writes_a_result_when_a_step_dies. Asserts B4's result file; reads the three shipped services and requires `TimeoutStartSec=infinity` in each; with the smoke lock held while the fake `pg-spawnd` waits on it, releases it and requires smoke `ok` in the result; requires no `KillMode=process` in the proof service; and a stub `systemctl` sees the proof service started with `--no-block` only after the result is written.
- X15. E2, changed. cargo target plangraph-cli::feeder::runtime::placement_record::tests::an_evaluated_row_carries_tier_and_factors. Asserts B2's inputs.
- X12. E4, changed. cargo target host_sync_streak::two_failed_cycles_record_reason_installed_and_wanted. Asserts B5's record.
- X13. E4, changed. cargo target host_sync_streak::success_clears_and_deferral_keeps_the_streak. Asserts B5's reset rule.
- X14. E4, changed. cargo target host_sync_streak::activation_starts_the_probe_with_trigger_release. Asserts B5's trigger with a stub `systemctl`.
- X17. E5, changed. cargo target build_proof::a_good_path_passes_and_reports_the_queue_wait_apart. Asserts B6's pass with a fake `codex` and `cargo`.
- X18. E5, changed. cargo target build_proof::a_sandbox_that_drops_the_flag_fails_though_settings_read_on. Asserts B6's `no_incremental_flag` while the environment says incremental.
- X19. E5, changed. cargo target build_proof::hidden_data_a_cold_folder_and_a_hidden_cache_each_fail. Asserts B6's other causes and `slow`.
- X20. E5, changed. cargo target build_proof::an_unchanged_hash_starts_none_and_a_changed_or_day_old_one_does. Asserts B7's due rule.
- X21. E5, changed. cargo target build_proof::an_unlisted_changed_or_expired_file_is_reported. Asserts B7's list through `--list`, an `until` that passed while the last proof is still current included.
- X22. E2, changed. cargo target oversight_pipeline::a_failed_proof_or_path_gives_one_alarm. Asserts B6's finding with computer and cause, also for a day-young pass of the previous release's path hash.
- X23. E6, changed. cargo target proof_lines::closing_a_change_without_a_line_is_refused. Asserts B8's refusal through `_deploy_pending` with the built binary.
- X24. E7, changed. cargo target proof_lines::a_line_measured_on_a_revision_with_the_change_clears_it. Asserts B8's release; an older revision, another item or a line that names only another touched area does not.

## Non-goals

No live feeder starts (the dry-only hold stays), no new placement rule, no harness version or login check, no automatic repair, no edit of host wrappers or relay scripts by the writer, no host list of its own.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The smoke verb reports a real run as passed or failed with a reason, and lists unrecorded runs. | X1 X2 X3 X16 |
| B2 | E2 | Feeder, spawn, balance, records and release are judged for every writer computer. | X4 X5 X6 X7 X8 X15 |
| B3 | E2 | A subject failing for an hour opens one incident with reason and owner; a failing sync gives one alarm. | X9 X10 |
| B4 | E3 | Every probe leaves a result without waiting for a build proof, and the units never cut a waiting probe. | X11 |
| B5 | E4 | Failed sync cycles are counted with their reason; an activation starts a probe. | X12 X13 X14 |
| B6 | E5 E2 | A writer path that does not build incrementally, warm, cached and under 30 s fails, and alarms; so does one with no proof of its current release and build path. | X17 X18 X19 X22 |
| B7 | E5 | A proof runs after a change or a day, not otherwise; foreign, changed or expired build files are reported by every probe. | X20 X21 |
| B8 | E6 E7 | A build or pipeline change does not close until a measured line covers each area it touched. | X23 X24 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`, one prepared failure that opens exactly one incident, and before closing this item its own lines for the areas it changed. Install order: host sync brings binary and Keeper code together; the lists of decision 9 are filled on each computer by the person who owns those scripts.
