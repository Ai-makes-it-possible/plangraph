# BUILD-CALLS-RUN-ON-THE-HOST-WITH-A-FREE-PLACE

- plan_source. `plangraph:BUILD-CALLS-RUN-ON-THE-HOST-WITH-A-FREE-PLACE`. SHA-256 e0ef0b9ab7368b231d5bca83345ce3a3939c9b71009335e0c3bcedd976ad5234 (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. b157842d4cb478d6000a9e0b61a2ac4156d983ef0a12e5eb619faf3a4c9a3562
- tree SHA-256. 9de73c6973364afde661c12e709f72a31cdf19f4c99edb533e7bf42b53a97191
- evidence_after_deploy. One working day of the relay log: no line where a call waited while another build host had a free place; on every host no `pg-rc-*` file, no relay block in the cargo wrapper and no unit `plangraph-rc-relay`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A `cargo check`, `clippy` or `test` of a writer clone runs on a connected build host with a free place, in a sandbox, with the files as they are now. Output and exit code come back. This replaces the Python stopgap with Rust.

Nothing of it is on `main`. `plangraph host-run` takes committed heads only and has no sandbox. It stays as it is.

## Commands

| Command | Runs on | Does |
| --- | --- | --- |
| `plangraph build-call -- ARGS` | writer host, from the cargo wrapper | puts the call in `~/.local/state/plangraph/build-calls/req`, waits, prints, exits with cargo's code. Exit 75 means: no remote place now, run it here. |
| `plangraph build-call agent` | writer host, over ssh from the relay | takes requests, packs the files, passes frames. |
| `plangraph build-call relay` | controller, user service | holds one ssh connection to each writer host, starts one `exec` per call on a build host, counts places, writes the log. |
| `plangraph build-call exec` | build host, over ssh from the relay | unpacks, runs cargo in the sandbox, sends output and exit code. |

## Decision sources

- Decided: the site file gets a table `[build_call]` with `writers = ["ID", ...]` and `places = { ID = N }`. Ids and ssh routes come from the host registry. Only the relay opens connections, so no build host and no writer host holds a key of another.
- Decided: a call goes to the build host with the most free places, never to its own host. A free place is `places` minus the calls the relay runs there. With none free, or with no living relay (no frame for 30 s), the client exits 75 at once. The wrapper keeps its local queue and asks again while it waits.
- Decided: a call is eligible for `check`, `clippy` and `test` without `--release`, `--fix`, `--target-dir` and without `UPDATE_*`, `INSTA_*` or `TRYBUILD` variables. Every other call exits 75. Only `RUST_BACKTRACE`, `RUST_LOG`, `RUST_TEST_THREADS`, `RUSTFLAGS` and `CARGO_TERM_COLOR` are passed on.
- Decided: the relay never runs two calls of one writer clone on one build host; for the second call that host has no free place. `exec` also holds an exclusive lock on the checkout folder from the unpack to the end of cargo, and exits 75 when it cannot take it.
- Decided: the pack is a snapshot commit made with a copy of the index and its own object folder: `git add -A -- .` (no ignored path is named), `write-tree`, `commit-tree`, `pack-objects --revs --thin` without the merge base with `origin/main`. The clone is not changed. A build host that lacks the merge base asks once for a full pack.
- Decided: the build host keeps one checkout and one target folder per writer host and clone path under `~/.cache/plangraph/build-calls`. A new target is copied from a seed that holds dependencies only (`cargo clean -p` of every workspace member). The seed is renewed after a successful call when it is older than a day. Folders unused for 8 hours are removed.
- Decided: dependencies are fetched outside the sandbox with `cargo fetch --locked` and a `CARGO_HOME` of its own that holds no credentials. The build runs with `--offline`.
- Decided: the sandbox is `bwrap` with `--unshare-all`, `--die-with-parent` and `--clearenv`. The system folders and the toolchain are read-only. `HOME` is an empty tmpfs. The source is mounted at the writer's own path and the target at the writer's own target path, so paths in the output are the same as a local call. `.git` is read-only. The compiler cache is off (`RUSTC_WRAPPER` and `CARGO_BUILD_RUSTC_WRAPPER` empty). Without `bwrap` the host takes no call.
- Decided: when the caller dies or is stopped, the client's file lock drops, the agent sends `cancel`, the relay closes the `exec` input and `exec` kills its whole process group.
- Decided: a broken connection or a failure of pack, unpack or sandbox is not a cargo result: the client exits 75. Every such error is also written to the relay's journal, not only to the caller.

## State and ownership

- The relay owns the places, in memory. A restart breaks the running calls, which then run locally.
- The relay log `~/.local/state/plangraph/build-calls/calls.jsonl`: one line per call with time, writer, build host, clone name, waited seconds, run seconds and exit code, and one line per refusal with the free places of every host.
- The writer clone is read only for this command.

## Call paths

- E1. `main.rs` dispatches `build-call` to `build_call::run`, which calls `client`, `agent`, `relay` or `exec`. Frames are JSON lines with base64 data.
- E2. `deploy/systemd/plangraph-build-relay.service` runs the relay on the controller.

## Reuse

- `site::host_run::route` for the ssh argument list, `pg_worker_core::hosts::HostRegistry`, `SiteConfig`.
- `pg_worker_core::host_profile::HostProfile::repo_of_origin` and the registry's repository root for the build host's base clone.

## Live steps after the merge

Put `[build_call]` in the site file of the controller, start the unit, replace the relay block of the cargo wrapper on each writer host with `plangraph build-call -- "$@"` (exit 75 falls through), then stop and remove `plangraph-rc-relay`, `pg-rc-run`, `pg-rc-box` and the `rc` folders on all hosts.

## Tests

X1 to X5 are in `rust/plangraph-cli/src/build_call/tests.rs`. They run relay, agent and exec as local processes with a real Git repository and a small cargo package. X3 needs `bwrap` and user namespaces; where they are missing it fails, it does not pass by skipping. All fail today.

- X1. E1, changed. cargo target plangraph-cli::build_call::tests::uncommitted_and_untracked_files_give_the_same_result_as_local. Asserts B1's equal exit code and output for a passing and a failing test, and for two overlapping calls of one clone with different source contents: with one build host the second exits 75, with two each gives the result of its own files.
- X2. E1, changed. cargo target plangraph-cli::build_call::tests::a_dropped_caller_stops_the_remote_build. Asserts B2's end of all processes.
- X3. E1, changed. cargo target plangraph-cli::build_call::tests::a_sandboxed_test_cannot_see_logins_write_git_or_connect. Asserts B3's three refusals.
- X4. E1, changed. cargo target plangraph-cli::build_call::tests::the_free_host_takes_the_call_and_none_free_returns_75. Asserts B4's choice between two build hosts and the log line.
- X5. E1, changed. cargo target plangraph-cli::build_call::tests::ignored_files_stay_and_a_pack_error_reaches_the_relay_log. Asserts B5's two lessons and that the writer's index is unchanged.

## Non-goals

- Release builds, commands that write files back, other tools than cargo.
- The local build queue and its order classes in the wrapper.
- A change of `plangraph host-run` or of writer placement.

## Acceptance

Command: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- build_call`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A call with uncommitted and untracked files gives the local result. | X1 |
| B2 | E1 | A dropped caller stops the remote build. | X2 |
| B3 | E1 | A sandboxed test program cannot list login folders, write .git or connect. | X3 |
| B4 | E1 | A call goes to a host with a free place. | X4 |
| B5 | E1 | Ignored files are not sent and a packing error is in the service log. | X5 |
| B6 | E2 | For one working day no call waits while another build host has a free place, and the Python parts are gone. | judged: needs the live hosts / no such line in the log and no stopgap file or unit on any host / `calls.jsonl` and `systemctl --user list-units 'plangraph-*'` on each host |
