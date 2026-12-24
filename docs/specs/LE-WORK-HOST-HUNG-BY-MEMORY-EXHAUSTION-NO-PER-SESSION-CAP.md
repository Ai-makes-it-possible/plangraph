# LE-WORK-HOST-HUNG-BY-MEMORY-EXHAUSTION-NO-PER-SESSION-CAP

- plan_source. Keeper item plangraph:LE-WORK-HOST-HUNG-BY-MEMORY-EXHAUSTION-NO-PER-SESSION-CAP as given in the spec brief, D-6813 D-6816 D-6818 D-6821; SHA-256 of its title line 85f6d34b6fcffe81ecbbdac3e40845e86194f02e75534aa70a450b09cbeca56e.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 839bd3258e8a60aec0ed8800389250eccaba0e6b1690f4a1cb728e8518595949
- tree SHA-256. 4fef54747ddd97fadb33d7123165d7744c12dfdea7e8a976e877a73ec9ef310b
- evidence_after_deploy. On each of the three fleet hosts: `systemctl is-active systemd-oomd` prints `active`; `systemctl --user show plangraph-work.slice -p ManagedOOMMemoryPressure` prints `kill`; `systemctl --user show UNIT -p MemoryMax` of one running job prints a number, not `infinity`. One drill with a host probe stopped shows the `worker-host-unreachable` alert with its last numbers in routing's inbox.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Every job the fleet starts on a Linux host has a memory ceiling, the sum of the reservations is admitted against one budget, a guard kills the largest job first, and build output never lands on a memory filesystem.

## Decision sources

What stands on the base: `pg-jail` attempts and worker runs have `MemoryMax` (`worker-core/src/scope.rs`, `run/group_unix.rs`). Every fleet entry already lowers its priority in one place (`priority::enter`, `priority::unit_properties`). `pg-spawnd worker-liveness` alerts `worker-host-unreachable` to routing within a minute. Disk floors and CPU pressure are part of placement. Guard templates are in `deploy/oom-policy.md`.

Decided:

- One module `worker-core/src/memory_caps.rs`. Classes follow `priority::Class`: agent `MemoryMax` 8 GiB, build 16 GiB, `MemoryHigh` 75 percent of it; overrides `PLANGRAPH_AGENT_MEMORY_MAX`, `PLANGRAPH_BUILD_MEMORY_MAX` (GiB).
- All capped jobs live under the user slice `plangraph-work.slice`. `enter(class)` does nothing when `/proc/self/cgroup` is already under the slice; otherwise it admits and then replaces the process with `systemd-run --user --scope --collect --slice=plangraph-work.slice -p MemoryHigh=.. -p MemoryMax=.. -- <same argv>`, so the pid stays. Call it before threads start.
- Budget: `PLANGRAPH_MEMORY_BUDGET` in GiB, else `MemTotal` minus 4 GiB. Reserved is the sum of `memory.high` of the units directly under the slice; a unit whose `memory.high` is `max` counts its `memory.max`, else its `memory.current`. When the slice cannot be read, a job is refused `memory_budget_unknown` where caps are required and warned otherwise. A job whose `MemoryHigh` does not fit is refused `memory_budget_exceeded: reserved R GiB, asked A, budget B`. Every job that passes `enter` or gets the unit properties is admitted here; a run the Python spawner starts is inside its starter's unit and takes no reservation of its own (no Python change). A race between two starts in the same second is accepted.
- `PLANGRAPH_MEMORY_CAPS=required` in the host environment file makes a missing user manager a refusal `memory_cap_unavailable`; without it the job runs uncapped with one warning line. Windows and hosted CI runners are unchanged.
- Kills are reported: after a writer turn and after a fast-check test step, `oom_kills()` reads `memory.events` of the own cgroup. A rise is written as the run record field `oom_kills` and into the check output as `memory cap exceeded`.
- The guard is `systemd-oomd`, set on the slice (`ManagedOOMMemoryPressure=kill`, `ManagedOOMSwap=kill`). Installing and enabling the system service is an operator step written in `deploy/oom-policy.md`.
- A cargo target or test temporary directory on tmpfs is refused or moved: a launch whose cargo target is on tmpfs refuses `cargo_target_on_tmpfs: <path>`; when `TMPDIR` or `/tmp` is on tmpfs, fast-check test steps get `TMPDIR=<cargo target>/tmp-tests`.
- Host probe facts add `tmp_fs`, `tmp_size_mb`, `tmp_used_mb`.
- The unreachable alert adds `last_numbers` (memory, swap, `/tmp` use and load of the last answered probe) and `power_cycle`, the text of `PLANGRAPH_HOST_POWER_CYCLE` in the host registry, or `none recorded`. The path itself is site data and never enters this repository.

Open point (owner): sessions started with `claude --bg` are children of the Claude daemon, so a launcher cannot give each one its own ceiling. Options: (a) cap the daemon unit as a whole; (b) start fleet sessions without `--bg`, one scope each, which changes how they are attended. Default, build (a): `claude-daemon.service` gets `Slice=plangraph-work.slice`, `MemoryHigh=40%`, `MemoryMax=50%` and `ManagedOOMPreference=avoid`, so that the guard does not take every session at once.

## State and ownership

No new state file. The kernel's cgroups are the reservation book.

## Call paths

- E1. `memory_caps::enter` is the first statement of each verb entry, before a request or a saved record is read, because it replaces the process: `plangraph-cli/src/main.rs` beside `priority::enter`, `native_writer_commands.rs::execute`, `resume_saved` and `resume`, and `native_batch_steps.rs::execute`. Never inside `execute_request`. A refusal exits non-zero with the reason on stderr, which the launcher records. A writer's codex child and its fast checks are inside that scope.
- E2. `memory_caps::unit_properties`, appended beside `priority::unit_properties` in `hand_run.rs`, `oversight/checks/item_review.rs` and `watchers.rs`, and the seat scope of `adapter_scope.rs`.
- E3. The kill report in `native_writer_session.rs` and `fast_checks.rs`.
- E4. The tmpfs check for launches and test steps.
- E5. `host_probe.rs`, `worker_host_liveness.rs`, `worker_liveness.rs`: facts and alert.
- E6. The units: new `plangraph-work.slice` named in `deploy/manifest.toml`, and `claude-daemon.service`.

## Reuse

`host_probe::parse_meminfo` for `MemTotal`. The alert goes through the existing outbox. `native_writer_host.rs` is near the file size limit: add nothing there.

## Tests

Fixtures give the cgroup tree, `meminfo` and mount table as directories and text, so no test needs a user manager except X4.

- X1. E1, changed. cargo target memory_caps::tests::a_launch_without_a_cap_is_refused_when_caps_are_required. Asserts B1's refusal and, when not required, the warning.
- X2. E1, changed. cargo target memory_caps::tests::a_reservation_past_the_budget_is_refused. Asserts B2's message from a fixture slice with two units, and admission when it fits, and `memory_budget_unknown` for a slice that cannot be read.
- X3. E2, changed. cargo target memory_caps::tests::unit_properties_carry_the_slice_and_both_ceilings. Asserts B1's properties for both classes and an override.
- X4. E3, changed. cargo target memory_caps::tests::a_job_over_its_ceiling_is_killed_and_counted. Asserts B3's kill of a fixture allocator in a 64 MiB scope while the test process lives; the test is marked ignored because it needs a user manager.
- X5. E3, changed. cargo target memory_caps::tests::a_raised_oom_counter_is_reported. Asserts B3's report line from fixture `memory.events` files.
- X6. E4, changed. cargo target memory_caps::tests::a_target_on_tmpfs_is_refused_and_tests_get_a_disk_tmpdir. Asserts B4's refusal and variable from a fixture mount table.
- X7. E5, changed. cargo target worker_host::liveness::tests::the_unreachable_alert_carries_the_last_numbers_and_the_power_cycle_text. Asserts B5's alert fields.
- X8. E6, preserved. cargo target deploy_manifest::deploy_manifest_names_every_unit_file_and_binary_target. Asserts B6's coverage of the new unit.

Run the ignored X4 once on a fleet host and put its line in the report.

## Non-goals

No change to `pg-jail` limits, to placement's CPU and disk rules, to Windows, or to hosted CI. No package installation by any program.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 E2 | A fleet job without a ceiling is refused where caps are required, and every unit carries one. | X1 X3 |
| B2 | E1 | A job that does not fit the host budget is refused with the numbers. | X2 |
| B3 | E3 | A job over its ceiling is killed, the host stays responsive and the run says so. | X4 X5 |
| B4 | E4 | No cargo target or test directory is on tmpfs. | X6 |
| B5 | E5 | The unreachable alert carries the last numbers and the power cycle text. | X7 |
| B6 | E6 | The slice and daemon units are deployed through the manifest. | X8 |
