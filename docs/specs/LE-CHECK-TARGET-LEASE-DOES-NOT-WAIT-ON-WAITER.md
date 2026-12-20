# LE-CHECK-TARGET-LEASE-DOES-NOT-WAIT-ON-WAITER

- plan_source. Controller item `plangraph:LE-CHECK-TARGET-LEASE-DOES-NOT-WAIT-ON-WAITER`, C64, batches B3 and B15.
- base commit. b8ad837be3d79e4bb41a7edc2548ef80a4538d60
- card SHA-256. 6e47f3fbc29e0072298a9a7be7cc4d22886bfdb69eb1b8c329c0271e3953d808
- tree SHA-256. a97aba41cfd133df86b5259e3c260b694fb4d8dd19f4e4c8112a6a5d7519a844
- evidence_after_deploy. Retain the first authorized build-host preflight receipt with the bound commit and observed outcome.

## Objective

Admit one preflight compiler per shared Cargo target while queued and stale jobs hold no compiler lease.

## Decision sources

Use the physical target identity produced by the same mount and target resolution as the cleanup lease (`src/plangraph/spawner/host_ready.py::_cargo_lease_for`). Resolve the requested candidate and the source ref, if any, at check admission. A changed source ref or cancellation makes that request stale. An explicitly pinned detached proof remains valid when unrelated refs move. Keep target wait, active compiler and terminal outcome distinct in structured preflight results.

## State and ownership

Use the existing per-target lock in exclusive mode for mutating preflight Cargo steps, including policy compilation and the train CLI fixture build. Acquire it before launch and release after child exit and any executable staging. Wait without a held target lease, using the existing bounded retry behavior and cancellation signal in `src/plangraph/spawner/host_ready.py::_cargo_lease_for`. Recheck staleness before retries and again after acquisition, before spawning. Emit the lifecycle records defined below. Count the running compiler from child start through exit, and exclude every waiting request. Cancel a running stale child through its process-group cleanup, reap it, then drop the lease and emit one red terminal record. Cleanup and crashes rely on the kernel lock and the existing ownership discipline.

## Call paths

Use the common admission scope for `tools/preflight.py::build_policy` and `tools/preflight.py::_main`'s local Cargo invocation and train CLI build. Keep cached-artifact reads under the existing read lease (`tools/preflight.py::reuse_policy`). A policy build retains the primary cleanup lease across compilation and staging of its keyed artifact. The policy and train CLI compiler paths use the same admission and evidence wrapper as the Rust family. Formatting or any noncompiling policy-only step stays outside the compiler count. The local and lane paths must share the admission scope.

### Env wrapper prefixes

The replan base is `0d1ee64bb394d473a578269abcf3b8ce77fd7dd4`, the five commits from PR #1511 applied to the current main branch.

The round-six replan applies to `rust/plangraph-cli/src/ci_select/preflight_cargo_argv.rs::compiler` and both consumers in `preflight_cargo_commands.rs`, `caller_timeout` and `process`. One classifier returns a compiler with its parsed prefix, an ordinary command, or a refusal. For a compiler, the caller gets `null` and Rust applies the prefix before resolving the target and acquiring its lease. For ordinary commands, the caller retains its timeout and Rust forwards the original argv. For a refusal, the caller retains its timeout and Rust exits 1 without launching any command. The refusal is written to stderr.

Recognize `env` and `cargo` by executable basename, including absolute and relative paths and the existing case-insensitive `.exe` form. For each `env` layer, read options first, consume one optional `--`, then consume every leading assignment. The next token is the executable. Repeat for a nested `env`, applying outer layers before inner layers. A supported prefix with no executable prints the environment through the ordinary command path.

| Form | Decision |
|---|---|
| `-i`, `--ignore-environment` | Clear the child environment before that layer's unsets and assignments. |
| `-u NAME`, `--unset NAME`, `--unset=NAME` | Remove the named variable. Names must be nonempty and contain neither `=` nor NUL. |
| `-C DIR`, `--chdir DIR`, `--chdir=DIR` | Accept one nonempty directory per layer. Resolve it against that layer's incoming cwd and apply it before the next layer or Cargo starts. Report a failed change as `preflight-process: env wrapper cannot change directory: {error}`. |
| `NAME=VALUE` | Set the variable, replacing any previous value. Split on the first `=` and preserve the value verbatim, including an empty value. Names must be nonempty and neither start with `-` nor contain NUL. NUL is invalid in values and directory operands. Assignments are still consumed after `--`. |
| `-S`, `--split-string`, `--split-string=VALUE` and attached forms | Refuse. Split-string would introduce a second command-line grammar. |
| `-a`, `--argv0`, `--argv0=VALUE` and attached forms | Refuse. Cargo dispatch uses the parsed executable and its own argv. |

The exact refusal for every unlisted or malformed prefix is `preflight-process: unsupported or malformed env wrapper prefix`. This includes missing or invalid operands, options after assignments or `--`, repeated chdir in one layer, standalone `-`, attached short option values, short clusters and unknown options. The classifier refuses an unsupported `env` prefix before attempting to infer its executable. Arguments after the leaf executable belong to that command.

With a compiler leaf, wrapper changes affect its environment and cwd, including the resolution of a relative `CARGO_TARGET_DIR`. Launcher-supplied revision binding and Cargo placement pin remain the admission authority even when a wrapper clears or edits the child environment. Standalone placement reads the effective request environment. With an active standalone mount list, an explicitly empty `PLANGRAPH_DISK_MIN_FREE_PERCENT` reaches the existing percent validator as an empty value. A wholly empty `PLANGRAPH_BUILD_MOUNTS` selects legacy placement. See `preflight_cargo.rs::prepare`, `preflight_cargo.rs::placement` and `docs/specs/WS-WORK-DRIVES-BUILD-POOL.md` D2.

`compiler` uses the same Cargo reporting flag recognition before and after the verb for `--help`, `--version`, `-h`, `-V` and clusters of `q`, `v`, `h`, and `V` that contain `h` or `V`. A delimiter after the verb ends Cargo flag scanning so forwarded child flags do not affect admission. `--list` remains a global reporting flag. See `preflight_cargo_argv.rs::compiles`.

## Reuse

Review r1 MED-2. Treat the five overlapping preflight scopes as one writer batch under `rust/plangraph-cli/src/feeder/selection.rs::pick_batch`. At the pinned base `tools/preflight.py` is 798 lines. The integrated file ceiling is 973 final lines. Before compiler admission, measure the combined committed file and each helper with `FILESIZE_REQUIRE_BASE=<base> python3 tools/check_file_size.py --head <candidate>` using the resolved commit IDs. Keep the helper bodies in the listed write paths. Land the shared reservation first within the batch so lock admission and baseline replay can reuse it. If the work must run in separate batches, finish the exact-proof reservation slice before either caller. If the final files would exceed their size limits, split and review the proposed extraction before continuing implementation.

The Rust preflight lifecycle uses the existing physical target lease and process-group supervisor, including cancellation-aware lease retries. It owns the deadline from launch and emits receipts after reaping the compiler and releasing its lease. Managed and standalone policy builds use the same admission and stage their result before returning it to the calling check. The Python adapters pass Rust requests and use their existing cleanup list for staged paths.

For the Rust port authorized in batch lck-1089, managed preflights call `plangraph ci preflight-process` and the native policy and train build commands. It owns exclusive retries, lifecycle receipts and child staging. The command uses the shared Cargo cache lock and the existing Rust process supervisor. The Python read lease still covers cached policy artifact reads, and the legacy Python bounded runner still covers affected tests.

### Lease evidence

Review r1 MED-3. Write each record as a flushed UTF-8 stderr line with prefix `PREFLIGHT_LEASE ` followed by one JSON object. The preflight owner writes this channel. Keep Cargo output in the captured command output printed to stdout by `tools/preflight.py::run` and `_main`. The exact-proof child inherits stderr and emits its own records. The build runner retains stderr with the result.

Emit rows only for a resolved Git comparison. A manifest-only checkout or an unavailable comparison still uses compiler admission and reaping. An unavailable comparison reaches each family's existing validation.

Each row has `version` (integer 1), `request_id` (a distinct opaque string per managed compiler admission), `base` and `head` (resolved full commit IDs), `target_id` (hex SHA-256 of the normalized physical lease path), `target_class` (`shared`, `private`, or `policy`), `step` (`policy_build`, `train_cli_build`, or `rust`), `phase` (`wait`, `active`, or `terminal`), `reason`, `at_ns` (nonnegative host monotonic nanoseconds), `pid`, `child_exit_ns` and `exit_code`. Omit raw target and lock paths. A policy target uses the primary lease identity even when its output directory is keyed by source. Use the same physical path for the hash and lock lookup, including platform case normalization where applicable.

- Emit at most one `wait` with reason `target_busy` on observed contention before sleeping. It carries null `pid`, `child_exit_ns` and `exit_code`.
- Emit at most one `active` with reason `spawned` after the compiler starts. It carries its positive process ID and null exit fields. A request with no started child has no active row.
- Emit one `terminal` after child reaping, executable staging where applicable and lease release, including handled pre-spawn refusal. Its reason is one of `completed`, `child_failed`, `stale_head`, `cancelled`, `lease_timeout`, `admission_failed`, `spawn_failed`, or `staging_failed`. It repeats the child PID if one started and sets `child_exit_ns` to the monotonic reap time. `exit_code` is the signed child return code when observed. Use null child fields for a terminal row without a child. `completed` requires a zero child exit code and successful cleanup. Interrupted jobs without a terminal record are incomplete evidence.

Join phases by `request_id` and compare admissions on one host by `target_id`. The active interval runs from the active row's `at_ns` to the terminal row's `child_exit_ns`. A terminal record after staging cannot extend the compiler interval.

## Tests

Place every case below in `rust/plangraph-cli/tests/preflight_cargo_admission.rs`. Use `rust/test_support/python.rs::command` to run the actual preflight CLI in a disposable fixture, with fixture-controlled subprocesses.

Add `two_preflights_share_one_compiler_without_counting_waiters` and `stale_preflight_releases_admission_with_terminal_receipt`. Spawn two real preflight commands with the same temporary target and a barrier-controlled Cargo child. Read the prefixed stderr lines during each run. Join the two request IDs on the same target ID. Assert one wait row for the queued request, no active row for it while the first compiler holds the target, nonoverlapping active intervals and one completed terminal per request. In a second run move the waiting source ref and assert a red exit, zero Cargo children and one terminal with reason `stale_head`. Also move a source ref after its active row. Assert the stale child is reaped, its terminal reason is `stale_head`, and the next request can use the target after the stale attempt has released it. The base's shared lease in `tools/preflight.py::_main` admits two Cargo children and emits no stale terminal result.

In `preflight_cargo_admission/command_cases.rs`, exercise both CLI doors with accepted and refused wrappers, assert wrapper environment and cwd at the child, and prove contention and reporting behavior with a held target lease. Run the standalone non-Unicode policy fixture from an environment with a binding to prove the fixture removes that binding along with the pin and mount list. Test the empty mount percentage at `preflight-process` with an active mount list. In `preflight_cargo_platform.rs`, exercise the one-shot kqueue poll decision on CI platforms with an injected result for pending, interrupted, exit and error, and retain the process-exit test for hosts that run kqueue.

## Non-goals

Keep Cargo's own locking, host placement and target selection intact. Scope the new ordering to managed preflights, with no fleet-capacity or unrelated Cargo pool changes (`rust/worker-core/src/cargo_pool.rs::acquire_check_slot_with`).

## Acceptance

Review r1 MED-1. Budget 30,000 routing tokens using the 32,000-token `NATIVE-CARGO-COMMAND-LEASE.card.yaml` estimate for the same Cargo admission and cancellation mechanisms. This slice has fewer production callers and needs a concurrent lifecycle and receipt fixture. This is a planning estimate.

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test preflight_cargo_admission` on a work host. The named regression cases must fail on the pinned base and pass on the implementation head.
