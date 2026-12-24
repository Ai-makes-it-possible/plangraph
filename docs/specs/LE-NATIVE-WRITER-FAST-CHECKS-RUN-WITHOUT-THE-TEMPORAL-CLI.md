# LE-NATIVE-WRITER-FAST-CHECKS-RUN-WITHOUT-THE-TEMPORAL-CLI

- plan_source. Keeper item plangraph:LE-NATIVE-WRITER-FAST-CHECKS-RUN-WITHOUT-THE-TEMPORAL-CLI as given in the spec brief, D-6983; SHA-256 of its title line cc609f573b6a5dc2557ebb2571a35f2b69c54932e5f3c703c142e3e415c5a026.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 901543223ec4205d79890391f1fcd52a5f2c94c81cf3d69d7861ecac272c574c
- tree SHA-256. 0d8cd2b3d3170638a3453dc907fb43362067af2f57f654eb5e4f8fea99776c81
- evidence_after_deploy. One native run on the workstation, started from a unit whose environment has PATH and HOME only, then `plangraph fast-checks --stamp-green FINAL_HEAD --fetch-lane PUSHED_REF` exits 0 and the run's `fast_checks.status` is `passed` with a `pg-worker` test step among its checks.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A native writer finds the Temporal CLI its worker tests need, and a launch on a host without one is refused by name.

## Decision sources

What stands on the base:

- Worker test steps run inside `ci-temporal` (`rust/plangraph-cli/src/fast_check_selector.rs::test_command`), which starts a server with `TEMPORAL_CLI`, else `temporal` on PATH (`rust/pg-spawnd/src/bin/ci-temporal.rs::run`). Neither is changed.
- The crash test that failed in run-c0cd63ce now skips under fast checks (`rust/worker/tests/process_crash.rs`). The server start above still needs the CLI.

Missing: nothing hands the CLI to the writer or its fast checks, and nothing checks for it before a launch.

Decided:

- One resolver, new file `rust/worker-core/src/temporal_cli.rs`. Order: `PG_TEMPORAL_CLI` then `TEMPORAL_CLI` from the process environment; then the same two keys from `~/.config/plangraph/plangraph.env` (read with `remote_steps::parse_env_file`); then `temporal` on the given PATH. A configured value that is not an executable file is an error and does not fall through.
- On success it gives two pairs, `TEMPORAL_CLI` and `PG_TEMPORAL_CLI`, with the same path. The writer turns and the fast checks of a native run get both.
- A launch is refused only when the pinned base commit has `rust/worker/Cargo.toml`: `git cat-file -e BASE:rust/worker/Cargo.toml`, where BASE is the SHA that `native_writer_host.rs::Host::prepare_at` pins (from `card.merge.base`, the record's `base_ref` or `refs/heads/alpha-good`). The checkout of `card.repo` is not looked at. Other repositories are not touched.
- At writer time a resolver error adds neither variable and does not end the run.
- Refusals: `temporal_cli_missing: set TEMPORAL_CLI in ~/.config/plangraph/plangraph.env` and `temporal_cli_not_executable: <path>`.
- `prepare_at` refuses, in the writer process, so the run ends `failed` with that reason before any writer turn. `plangraph codex-host-readiness` reports the same text as a point named `temporal`.
- The operator adds the line to the host environment file on a host where `temporal` is not on PATH. Remote fast-check hosts use their own environment file and are not changed here.

## State and ownership

No stored state. The host environment file is read, never written.

## Call paths

- E1. `native_writer_host.rs::Host::command` and `native_writer_sandbox.rs::apply_env`: the environment of fast checks and of writer turns. `apply_env` clears the environment, so it must add the pairs itself.
- E2. `native_writer_host.rs::Host::prepare_at`: the pinned base of a launch.
- E3. `codex_readiness.rs::check`: the readiness list.

## Reuse

`remote_steps::parse_env_file` and `env_check::can_execute` from worker-core. `native_writer_host.rs` is near the file size limit: add one call there.

## Tests

- X1. E1, changed. cargo target temporal_cli::tests::the_host_file_supplies_the_cli_when_the_environment_has_none. Asserts B1's order and both pairs, with a fixture home and an empty environment, and an error for a configured file that is not executable.
- X2. E1, changed. cargo target native_writer_host::sandbox_tests::fast_checks_and_writer_turns_get_the_temporal_cli_from_the_host_file. Asserts B1's variables on the fast-check command and on the writer command of a fixture host, and that a resolver error adds neither variable.
- X3. E2, changed. cargo target native_writer_host::base_tests::a_pinned_base_with_the_worker_crate_needs_a_temporal_cli. Asserts B2's refusal where `base_ref` has the crate and HEAD and `origin/main` do not, and admission where only HEAD and `origin/main` have it.
- X4. E3, changed. cargo target codex_readiness::tests::readiness_reports_a_missing_temporal_cli. Asserts B3's `temporal:` row.

## Non-goals

No change to `ci-temporal`, to the test selection or to the rule that worker test steps drop `PG_TEMPORAL_CLI`. No download or install of the CLI.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A launch with no `TEMPORAL_CLI` gets the path of the host file in fast checks and writer turns. | X1 X2 |
| B2 | E2 | A launch whose pinned base has the worker crate, on a host without a usable CLI, ends `failed` by name before any writer turn. | X3 |
| B3 | E3 | Readiness names the missing or non-executable CLI. | X4 |
