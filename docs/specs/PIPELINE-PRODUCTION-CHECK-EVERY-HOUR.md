# PIPELINE-PRODUCTION-CHECK-EVERY-HOUR

- plan_source. keeper item plangraph:PIPELINE-PRODUCTION-CHECK-EVERY-HOUR (owner order, 2026-12-23). Source digest SHA-256 4e99bc41a64c59bc9700390d6a5b0368bbdfc4f6773611cd969f4378d44d9021 (of the item's block in the writer brief).
- base commit. 783d0716bd82eb34d8169a8c00943527220638e7
- card SHA-256. e506030be35e11309ac38b5e64fcdb84909927ecd19cb1fb13e7138eacb47946
- tree SHA-256. 3b5f7d47a30790c8d40e711f676982fa42ee0f1d9f10948d5d53dd4656a9d498
- evidence_after_deploy. One result per writer computer for each of 24 consecutive hours and one with trigger `release` after a release, read with `plangraph oversight pipeline show --json`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A program checks every hour, and after each release, that feeder, spawner, balancing, run records and release sync work on every writer computer.

## Decision sources

What exists at the base:

- The oversight runner, registry and inbox: `rust/plangraph-cli/src/oversight/runner.rs::run_checks`, `rust/plangraph-cli/src/oversight/checks/mod.rs::CHECK_IDS`, `rust/plangraph-cli/src/oversight/checks.toml`. A check has 30 seconds (`oversight/mod.rs::CHECK_TIMEOUT`), too little for a run.
- The production writer: the feeder's card has `run_kind: native-codex` (`feeder/mod.rs:278-281`), which `spawn.rs:297-301` sends to `placement.rs::native_spawn`, not to the checkout path. A native run works in its own worktree under `runs/<run-id>/worktree` and then runs gates and review (`docs/native-codex-writer.md`).
- The feeder dry tick: `plangraph feed --once --dry-run --live-facts` (`feeder/runtime/command.rs::options`) prints one JSON row with `would_start`, `first_refused` and `placement` (`winner`, and per computer `load_per_core`, `rank`, `refusal`; `feeder/runtime/placement_record.rs::evaluate`). The shipped `pg-feeder.service` is dry only.
- Spawn: `rust/pg-spawnd/src/spawn.rs::spawn`; `PG_SPAWND_ADAPTER` replaces the adapter in tests (`adapter.rs::command`). Naming a `host` is refused while placement is on (`spawn.rs:69-77`).
- Remote reads over the host registry: `oversight/collect.rs::targets` and `::remote_command`.
- Incidents with a goal item and a once-only marker: `oversight/checks/run_failures.rs::deliver`.
- A failed release step opens a finding per revision and step (`host_sync_release/rollout.rs::finding`), in the failing computer's inbox only. A new main tip gives a new subject, so failures in a row are not counted.
- HARNESS-HEALTH-CHECKED-ON-EVERY-HOST is specified, not built. Nothing here depends on it; it checks harnesses, not a whole run.

What is new: a smoke verb, an hourly probe per computer, one check that judges five subjects per computer, a sync failure streak.

Decisions:

1. Every writer computer produces facts; only the keeper computer judges them. A dead computer then still alarms, and one place opens incidents, so there is one per failure.
2. Judged subjects, `<computer>:<subject>`, owner of the repair in brackets:
   - `feeder` [routing]: passes when the dry row names at least one item and a computer (`would_start`, or `first_refused` with `placement.winner` or `host`), or says `no_eligible_item`, `tick_budget` or `non_writer_host`. An `error` row, or one that `feeder/shadow.rs` classes unavailable, fails.
   - `spawn` [attended-impl]: passes when the smoke result is `ok`.
   - `balance` [routing]: fails when the row holds no evaluated placement, or an evaluated one without a `winner` (every computer refused, for example on readings older than 120 seconds, `docs/feeder-decision-evidence.md`); the signal carries the row's `reason` and the refusals. With a winner, it fails when another candidate without a refusal, of the winner's tier, has `load_per_core` more than 0.25 below the winner's and a strictly higher chooser score (the smallest of its CPU, memory and disk factors, `admission/decide.rs:240-244`). An equal score passes, since the configured tie order then decides. The CPU factor is the chooser's headroom on projected load, reserved work and the new request included (`admission/decide.rs:191-192`), so lower measured load alone never fails; neither does a busier computer with more memory or disk room: the chooser weighs all three (`:240-244`) after its tier (`:301-320`). A winner the chooser kept because it was the last one (`:322-328`) passes. For this the chooser returns per candidate its tier, its score and its CPU, memory and disk factors and whether the winner was kept (`admission/decide.rs`, `ledger.rs` fills none for a reused reservation), and the feeder's placement row records them (`placement_record.rs::evaluate`).
   - `records` [attended-impl]: passes when the smoke output carries the `unrecorded` list and it is empty.
   - `release` [attended-impl]: fails when the sync streak is at least 2, or the installed revision differs from main and that main tip is older than 2 hours. One signal names computer, reason, installed and wanted revision.
3. A result older than 2 hours, or an unreachable computer, fails all but `release` with `no hourly result`.
4. An incident is due when a subject has failed for 3600 seconds. The check keeps `failing_since` per subject in its stored data and clears it on a pass. The marker is `Pipeline failure <computer> <subject> since <time>:`; a second run finds it and writes nothing.
5. The check period is 900 seconds, so the incident follows the hour mark within 15 minutes. The probe itself runs hourly.
6. The smoke run is the production writer path, routed like any writer run (no `leg`). The card has the feeder's shape without `item_key`: `run_kind: native-codex`, `repo` (the throwaway clone), `files` (the one file), `estimate_tokens`, plus `base_ref: refs/heads/main` and a `review_dir` below `pipeline/`; no `push_ref`, so nothing leaves the computer. No `host` argument; the throwaway repository is on no public allowlist, so the run cannot move away (`src/plangraph/spawner/overflow.py:278-281`). Judged is what the item asks: the run started, committed and ended. Gates, review and exit code are reported and not judged, since on a throwaway repository they say nothing about production. Cost: about 24 writer runs per writer computer and day plus one per release, each with whatever gate fix turns and review seats a native run starts; it is subscription quota, not money.

## State and ownership

- `pg-spawnd pipeline-smoke --json` creates a bare origin and a clone with one commit on `main` below the spawner state folder `pipeline/`, spawns the card of decision 6 and waits at most 1800 seconds. `ok` means: the run ended, its record names a final head other than the base, and that commit in the run's own worktree holds the named file. No commit is a failure with the record's reason. A run not ended in time is cancelled and reported as `smoke_timeout`. After a pass it removes the run's worktree with `git worktree remove` and then both repositories; it keeps the last 3 failing ones and removes older ones the same way. It takes a lock that a second smoke waits for, so two never overlap; the 1800 seconds start once it holds the lock.
- The same output carries `unrecorded`: run folders and slot bindings older than 5 minutes without a readable record (`records_inventory.rs::run_record_paths`, the worker-core `slots.rs::SlotTable`).
- `plangraph oversight pipeline probe --trigger hourly|release` runs the feeder dry tick (limit 300 seconds) and the smoke verb (its own limit, so a wait for the lock is no failure) as subprocesses, then writes `pipeline/result.json` atomically below the plangraph state folder (schema, time, computer, trigger, installed revision, feeder row, smoke output). A step that dies or passes its limit is killed and recorded as its failure; the file is always written.
- `plangraph oversight pipeline show --json` prints that file and the current sync streak. It writes nothing.
- `host_sync_release/sync_streak.rs` owns `sync-streak.json`: count, first failure time, step, reason, installed and wanted revision. A failed cycle in `rollout_cli.rs::run_cycle` adds one; a successful activation or a current release removes the file; a deferral or `--dry-run` changes nothing. `unknown` stands for a revision that could not be read.
- After an activation of a new revision (the activating path, after `snapshot.finish()`, `rollout_preflight.rs:357-358`) the release starts `pg-pipeline-check-release@<revision>.service` with `--no-block`. `finish_cycle` also runs on every cycle whose release is already current (`rollout_preflight.rs:214`); such a cycle starts nothing. The unit is a template with one instance per revision, because a start of a running unit is dropped and the next activation can come while a probe still runs (the host-sync timer fires every ten minutes). Queued instances take the smoke lock in turn. A failed start is logged and does not fail the release.

## Call paths

- E1. `pg-spawnd pipeline-smoke --json`, the new smoke verb, run by the probe on the computer itself.
- E2. `plangraph oversight run --due` on the keeper computer, row `pipeline.production` (`hosts = ["keeper"]`, `period = 900`, `to = ["attended-impl", "routing"]`). It reads its own result and runs `pipeline show --json` on each registered writer computer through `collect.rs::remote_command`, in parallel, each within 8 seconds.
- E3. `plangraph oversight pipeline probe`, started by `pg-pipeline-check.timer` (hourly, `Persistent=true`) on every host and by the release template; on a computer that takes no writers it writes a `non_writer_host` pass. Both are `Type=oneshot` with `TimeoutStartSec=infinity`: every step keeps its own limit, and the four-hour deadline of a run starts when it holds the smoke lock, so a run that waits for the lock is never killed before it wrote its result. Both take `WorkingDirectory`, `EnvironmentFile` and `KillMode=process` from `pg-feeder.service`, so the run finds its tools and its supervisor outlives the unit. The template is in the `files` of the hourly unit's `deploy/manifest.toml` entry, which enables the timer only.
- E4. `plangraph host-sync run`, which counts failures and after an activation starts the release instance of E3.

## Reuse

Call `run_checks`, `collect::targets`, `collect::remote_command`, `spawn::spawn`, the feeder command and `records_inventory`. Move the goal, marker and delivery steps of `run_failures.rs` into `checks/incident.rs` and use them from both. New goal item: `plangraph:PIPELINE-PRODUCTION-FAILURES`. Do not write a second placement scorer, feeder or inbox.

## Tests

Slice S1, spawner: X1 to X3. Slice S2, probe and check: X4 to X11 and X15 (needs only the S1 verb name; tests use a fake `pg-spawnd`). Slice S3, host sync: X12 to X14, files separate from S1 and S2. All fail on the base.

- X1. E1, changed. cargo target pipeline_smoke::a_committing_run_passes. Asserts B1's pass result: a fake adapter records the card (`native-codex`, `base_ref`, no `host`) and commits in the run worktree, and a gate exit after the commit still passes; fails on base (unknown verb).
- X2. E1, changed. cargo target pipeline_smoke::a_run_without_commit_fails_with_reason. Asserts B1's failure with its reason, and `smoke_timeout` with a cancel for a run that does not end.
- X3. E1, changed. cargo target pipeline_smoke::a_run_folder_without_record_is_listed. Asserts B1's `unrecorded` list.
- X4. E2, changed. cargo target oversight_pipeline::feeder_fails_on_bad_and_passes_on_good. Asserts B2's feeder subject over fixture result files.
- X5. E2, changed. cargo target oversight_pipeline::spawn_fails_on_bad_and_passes_on_good. Asserts B2's spawn subject.
- X6. E2, changed. cargo target oversight_pipeline::balance_fails_on_bad_and_passes_on_good. Asserts B2's balance subject: a busier winner whose chooser score is not lower passes; an equal-score candidate with lower load and every factor at least the winner's passes; a dominated winner fails; an evaluated row with every computer refused fails.
- X7. E2, changed. cargo target oversight_pipeline::records_fails_on_bad_and_passes_on_good. Asserts B2's records subject: a smoke output without the list fails.
- X8. E2, changed. cargo target oversight_pipeline::release_fails_on_bad_and_passes_on_good. Asserts B2's release subject.
- X9. E2, changed. cargo target oversight_pipeline::an_hour_old_failure_opens_one_incident_with_reason_and_owner. Asserts B3's single incident over two runs with a fake Keeper.
- X10. E2, changed. cargo target oversight_pipeline::a_failing_sync_gives_one_alarm. Asserts B3's one finding naming computer, reason, installed and wanted, from a streak of 2.
- X11. E3, changed. cargo target oversight_pipeline::probe_writes_a_result_when_a_step_dies. Asserts B4's result file, and that a probe which waits for a held smoke lock longer than its deadline still writes its result, the deadline counting from the moment it holds the lock and ending a run that exceeds it.
- X15. E2, changed. cargo target plangraph-cli::feeder::runtime::placement_record::tests::an_evaluated_row_carries_tier_and_factors. Asserts B2's inputs: the dry row the judge reads holds tier and factors.
- X12. E4, changed. cargo target host_sync_streak::two_failed_cycles_record_reason_installed_and_wanted. Asserts B5's streak record, against a failing fixture.
- X13. E4, changed. cargo target host_sync_streak::success_clears_and_deferral_keeps_the_streak. Asserts B5's streak reset rule.
- X14. E4, changed. cargo target host_sync_streak::activation_starts_the_probe_with_trigger_release. Asserts B5's release trigger, with a stub `systemctl`: each activation starts the instance of its revision, a later cycle with that release already current starts nothing.

## Non-goals

No live feeder starts (the dry-only hold stays), no new placement rule, no harness version or login check, no automatic repair, no change of the existing feeder checks, no host list of its own.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The smoke verb reports a real implement run as passed or failed with a reason, and lists unrecorded runs. | X1 X2 X3 |
| B2 | E2 | Feeder, spawn, balance, records and release are judged for every writer computer. | X4 X5 X6 X7 X8 X15 |
| B3 | E2 | A subject failing for an hour opens one incident with reason and owner; a failing sync gives one alarm. | X9 X10 |
| B4 | E3 | Every probe leaves a result, also when a step dies. | X11 |
| B5 | E4 | Failed sync cycles are counted with their reason, and an activation starts a probe. | X12 X13 X14 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`, and one prepared failure that opens exactly one incident.
