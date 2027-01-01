# Fast writer, L2 and PR checks

Install `requirements-ci.txt` in a virtual environment (includes pytest-xdist),
activate it, then use bounded selection for writer and L2 checks:

```sh
python3 tools/affected_tests.py --base origin/main --local --files-only --run
```

The native `plangraph affected-test-run` command accepts a selected test plan
on stdin. The Python CLI retains its checkout-local execution path. On Linux
the native runner owns its process scope and records its PID and start tick.
`PG_AFFECTED_TIMEOUT_SECONDS` overrides the default budget (540 seconds for local
plans, 1,500 otherwise). The runner kills the process group, waits for its live
members to exit, then reaps the leader and records the result. For a moment `/proc` can
still show a member as running that is already dying and has left the scope. Reconciliation
verifies a killed runner's original PID is gone before releasing protection for its run directory.
When the selected tests require a fleet helper build, the runner keeps the
caller's Cargo wrapper ahead of a rustup bin directory already on PATH.

The compatibility selector also uses the bounded checkout hash from
`plangraph affected-tree-hash ROOT` before classifying a retry as flaky.
The hash records symlink targets as text and skips classification when the
checkout identity cannot be established. For PostgreSQL selection, it calls the
native source classifier with a deadline. When that helper is unavailable, only
the explicit Keeper fixture paths are classified as PostgreSQL tests.
The Rust Keeper targets that need the PostgreSQL fixtures, `keeper_decision_reads` among them, are
listed by name in `.github/workflows/tests.yml`; `ci_merge_policy` checks that list.

Affected PR CI runs the selector without the local flags. The local selection stops at 39 test files,
except for a change under `src/plangraph/spawner/`, `planner/` or `routing_support/`, which selects every
test that reaches it (the pre-push hook keeps the bound with `--keep-local-bound`).
The Rust workflow replay checks uncapped queue pytest selection and verifies
the whole PostgreSQL partition runs when the queue selects that suite.
The workflow tests cover push, merge queue, schedule and manual dispatch triggers.
Writer admission tests set `PLANGRAPH_PROC_ROOT` to a shared idle sample and
use private busy samples to test refusals, claim return and resume.
The shared replay uses real Git commits to check queue selection and the full
fallback. Gate tests reject a narrower suite or package list and cover the
first landing with a comparison base that still requires full coverage. These jobs install the pinned
Rust toolchain without loading compiler-cache settings from the PR checkout.
The shared-helper test stages `pg-spawnd`, `plangraph`, `pg-policy` and `pg-placement-rules` from the
configured release target. The exposure test verifies that the Python jobs receive the staged
`plangraph` and `pg-policy` paths. The B15 priority replay checks stable batch selection
and compile admission against saved records.
The `ui` and `browser` jobs take `pg-page-check` from `web-tools`. The first UI shard
also runs the browser probe against an off-screen fixture and runs the full browser
save test against the jailed build, a disposable PostgreSQL and Keeper. See
[interface checks](ci-gate.md#interface-checks).

The gateway transport tests judge Windows launcher names by the CLI lookup's
default `PATHEXT` suffixes, so they run on every platform.

### PostgreSQL selection

Local affected checks and landing replay use the Rust `postgres-test-source`
classifier. A SQLite import excludes a test selected only by the keeper import heuristic.
`plangraph postgres-tests HEAD` reads test names and source from the requested
Git revision.

### Fast-check plans

The CI dependency test checks that both Linux Rust jobs use the shared hashed lockfile when
running the fast-check integration tests.
The fast-check plan tests verify the selected steps and whether affected pytest
already includes the bare-Python subprocess guard.
For an owned checkout with a CI selector, a refused build mount leaves no check
state or slot lease.

The hermetic landing fixture uses `plangraph ci executable --spawnd` to find the
dispatcher staged beside its fixture CLI, so the test can keep its stub-only `PATH`.
The remote prompt test uses the shared `train_cli` fixture during setup. The fixture
gives a cold checkout build its own deadline and shares one build across xdist workers
before the test passes the CLI path to its isolated worker.

`pg-host-readiness --project PATH` checks that Cargo starts for both the
checkout's `rust-toolchain.toml` pin and `stable`. A broken stable Cargo
component appears in its errors with the rustup repair commands. Fast-check
pytest subprocesses inherit the checkout pin when they invoke Cargo from
temporary fixture repositories.

`plangraph env check` counts a program only when the current user may start it, not when any execute bit is set.

The selector's optional PostgreSQL pass needs both the server binaries and
`psycopg` in the test interpreter to start a throwaway cluster. It reports a
skip when either dependency is missing. An explicit `PLANGRAPH_TEST_PG_DSN`
selects the authorized database and reports any missing dependency as a failure.
Rust Keeper integration tests share the affected runner's disposable cluster setup.
Fixture commands keep the cluster alive and pass environment values and removals to children.

For a train resolution, set `--base` to the start of the fix range and use
`--local --files-only --run -n 2`. Run the push checks with
`python3 tools/preflight.py --base <range-base> --head HEAD --lane`.
The Bash guard rejects full-tree pytest on `land/*` and `lane/*` worktrees.
For an operator-approved exception, supply its D-id in
`PLANGRAPH_FULL_PYTEST_D_ID` in the hook's environment.
The base must exist locally. The tool diffs the merge base against the working tree,
including staged, unstaged and untracked files. JSON output explains the plan;
without `--run` it only prints the plan. Invalid refs fail rather than selecting nothing.

The Rust `plangraph fast-checks` planner omits untracked `reviews/status.txt` and
top-level `reviews/*.log` writer outputs. Tracked changes under `reviews/` still
participate in selection.

Run the spawner's review receipt tests with
`cargo test -p pg-spawnd --bin pg-spawnd review_check_receipt_tests` from `rust/`.
`review_check_receipt_tests` is a module in the binary's unit-test harness.
`--workers 4` overrides the default `-n auto`; `PYTEST_XDIST_AUTO_NUM_WORKERS=4`
also caps auto on resource-constrained hosts. Exit status propagates pytest failures.
`--run` is quiet (`-q --tb=short --no-header`, only durations over 1 s); `--loud` restores
pytest's default report. After a failed run (exit 1, at most 50 failed ids) the failed ids rerun
with `-n0` and at the first worker count, with a tree hash around every run. `FLAKY (...)` needs
an explicit pass on both reruns and equal hashes; `FAILED-IN-PARALLEL` is a pass at `-n0` and a
failure at the worker count; `FAILED-THEN-PASSED` is a pass after the tree changed. When every
failure is `FLAKY`, none timed out and `--maxfail` did not stop the run, the tool prints
`FLAKY-ONLY: N flaky test(s) do not fail the run` and the pytest batch passes; any other label
keeps the exit status of the first run. A test that failed by `TEST-TIMEOUT` is never rerun.

Disk hygiene can reap marked `pg-affected-*` scratch after three idle hours
above the cleanup floor. The runner's in-directory lease protects the scratch
while the selector or its pytest controller still uses it.

Pytest CI environment (read by `tests/conftest.py`, implemented in `tests/_split_ci_environment.py`):

- `PYTEST_SHARD=INDEX/COUNT` keeps one shard; an `xdist_group` stays whole in one shard.
- `PYTEST_SHARD_DURATIONS_FILE`: JSON object of canonical test ID to nonnegative seconds;
  shards are then balanced by recorded duration (unknown tests weigh 1 s) instead of by hash.
  When `PYTEST_SHARD_BOUND_SECONDS` or `CI_STEP_SECONDS` is set (and in
  `python3 tests/_split_ci_environment.py --split-check --shards N --durations FILE --bound S`),
  shard selection fails if any shard's estimate exceeds 70% of the bound (`PYTEST_SHARD_WORKERS`
  or the active xdist worker count scales parallel test time).
- `PYTEST_SHARD_DURATIONS_OUT`: path where a fully green run writes the same JSON, summing
  setup, call and teardown per canonical test ID (xdist `@group` suffix removed).
  The selector publishes one pair of maps from a green landed run with all timing
  artifacts for both backends from the same attempt. Without a retained pair, the
  shards use the committed maps if present or hash sharding.
  Full runs use four general shards and six on PostgreSQL. Affected runs keep their smaller matrices
  where the hosted or Postgres job already uses three shards.
  The Python shards start after the job that builds the shared release helper,
  so a waiting shard holds no runner. Every run that selects Python shards, full
  or affected, builds the helper in that one job; a shard that finds no whole
  helper of its tree fails and never compiles it. After a failed helper the shards are skipped and ci-gate is red. A
  failed `postgres-fixtures-build` (merge runs only) skips `postgres-fixtures`
  and keeps ci-gate red too; the shared-helper rules replay both verdicts.
  The shared release helper stages its binary from the runner's Cargo target,
  using `rust/target` when the runner does not specify a target directory. The
  fleet helper exposes that checkout's CLI to the ready and train fixtures
  through `PLANGRAPH_CI_BIN` and `PLANGRAPH_TEST_CLI`, and stages the pg-spawnd
  routing library `libpg_spawnd.so` with it, exported as `PLANGRAPH_ROUTING_LIB`.
  The Postgres collection check and test run both omit unmatched keeper test globs.
  CI contract tests check each full-tier selector consumer and Python install by job and YAML
   field, including both Python matrices and their timing uploads. The README smoke job
   installs the hashed dependency lock and imports Plangraph from the checkout's `src` directory.
- `PYTEST_SHARD_SLOWEST_OUT`: path updated incrementally with in-flight and slowest completed
  tests so `bounded-step` prints them when a shard hits `CI_STEP_SECONDS`. Pytest
  gives the serialized snapshot to `pg-spawnd ci-slowest-snapshot FILE` for atomic
  publication. An unavailable diagnostic destination leaves the test outcome intact.
  The Windows spawner job installs the pinned pytest dependencies to exercise
  this publication path.
- `PYTEST_SHARD_TELEMETRY_OUT`: path where `bounded-step` writes per-shard wall duration, bound,
  and exit status JSON (uploaded from the `pytest` CI job as `pytest-shard-telemetry-<shard>`).
- `PYTEST_QUARANTINE_FILE`: JSON ledger mapping a canonical test ID to
  `{"owner": "plangraph:<ITEM-KEY>", "starts": <ISO UTC>, "expires": <ISO UTC>}`. Both
  timestamps must carry a UTC offset and `0 < expires - starts <= 48 h`; the owner must be a
  `plangraph:` item key. Any other entry is a usage error, never a silent quarantine.
- `PYTEST_QUARANTINE_AS_OF`: the shared UTC run timestamp (ISO, with offset) that decides
  which windows are active (`starts <= as_of < expires`); a window that has not begun or has
  expired blocks as normal.
- `PYTEST_QUARANTINE_MODE`: `blocking` (default) deselects active quarantined tests;
  `quarantine` runs only them, and an empty selection is not a failure; `xfail` runs every
  test and marks the active quarantined ones non-strict xfail, so they report but cannot fail.
- Without `PYTEST_QUARANTINE_FILE` the committed ledger `tests/quarantine.json` (same format)
  applies in `xfail` mode as of the current UTC time (or `PYTEST_QUARANTINE_AS_OF`).
- `PYTEST_TEST_TIMEOUT`: seconds each setup, call and teardown phase may take (default 300,
  `0` turns it off for the run). Use `@pytest.mark.timeout(seconds, reason="...")` to override
  a test's budget. Disabling the timeout or exceeding the default requires a nonempty reason.
  A phase over budget reports `HUNG <nodeid> (<phase>)` with its stack and preserves
  `TEST-TIMEOUT <nodeid> (<phase>) exceeded <N>s` for report readers. Timeouts fail even
  under xfail. When the interpreter cannot handle the alarm, faulthandler dumps all threads
  after a 60-second grace. On Linux, the watchdog ends the stuck worker after cleaning up
  processes it can tie to the timed-out test, including detached processes that inherit
  the test's token. The affected runner keeps its timeout records and skips reruns of hangs.
  A cold Cargo build can use `timeout_extended(seconds)` to pause the phase budget for that step.
  The train CLI fixture uses a 600-second build limit, with process-tree cleanup on timeout.

Pytest supports expiry-bound quarantine selection. The part-entry replay is
tracked by `LE-CI-FLAKE-ENTRY-REPLAY`. The nonblocking job, retry ledger and
Keeper reporting are tracked by `LE-CI-FLAKE-RETRY-QUARANTINE-WIRING` and
require a workflow `Gate-Edit` decision.

Selection follows transitive AST imports in src/ and tests/, plus test references
to filenames for subprocess consumers. Changed tests select themselves.
The push hook uses `--local --files-only` to keep up to 39 test files, giving
priority to policy checks, changed tests and direct consumers. A changed package
initializer selects local tests that explicitly import the package or a changed
export. Local selection stops at re-export boundaries. The selector reports
additional files deferred to CI. Workflow-only changes select CI regression
tests in local preflight and the affected PR tier. GitHub merge groups use
[the docs-only exception or the full suite](specs/CI-RUNS-ONCE-PER-TREE.md)
on the queue candidate. Train and `ci-full` pull requests
targeting main can also run full CI or reuse a verified dispatch.
Policy and workflow edits run the matrix, workflow-name and draft-lane checks early. Guarded CI runs upload a
[head-bound pytest receipt](ci-gate.md#tree-wide-guard-evidence) from a probe that clears the `PYTEST_SHARD` family.
The Rust fixture uses installed pytest and the real affected wrapper for both routes and checks a prefix-colliding sibling.
It compares the unsharded collection with the receipt and replays the gate using the workflow's range environment.
Bounded `plangraph fast-checks` also selects Rust tests that name a changed
Python input, including the Keeper priority fixture for `store_input.py`.
The `ci_workflow_rules` suite uses the checkout-built selector to verify that
each Python input to native review routing, GO verification, and apply-batch
is registered and independently selects Rust CI.
The Linux Rust workspace job installs pinned Python dependencies for every affected
Rust test plan because it can include CLI tests that invoke pytest.
Outside file-only local preflight, conftest/shared helpers, config, and deleted or unmapped files can
select the full suite. AST cannot establish arbitrary runtime, plugin, or filesystem dependencies.
Request full verification when changing behavior with those dependencies.

The full CI jobs on the **merge candidate into main** use the full runner
invocation described in [CI gate](ci-gate.md).

```sh
python3 tools/affected_tests.py --full --run -n auto --maxfail 10
```

The full run and the main push use the same affected-tests runner, including per-test
timeout records and the job's shard environment. Landing checks successful execution of
that runner on every SQLite and Postgres shard of the evidence attempt.
Conservative fallback is the exception for PR changes that cannot safely be mapped.
Browser tests retain their separate explicit invocation and dependencies.
PowerShell shim tests warm the interpreter once per pytest worker with a 120-second
startup budget, then give each shim invocation 60 seconds. The subprocess guard
flags statically identifiable PowerShell, Node and Cargo launches with limits below 30 seconds.
Targets: typical affected run under 3 minutes; full parallel run under 8 minutes.
These are performance goals, not assertions to weaken when a host is overloaded.

### Workspace test inventory

Fast checks run `cargo nextest list --workspace` before compiling the selected
test targets when the main Rust job is selected or a workflow changes.
Nextest must report at least one case for each harness-free integration target.
Fast checks use the same Cargo for listing and metadata, including on hosts
whose login PATH omits the Cargo bin directory. Metadata resolves member globs
and exclusions before the check reads the harness declarations.

The suite-selection replay (`rust/test_support/ci_workflow_selection.rs`) runs the workflow's own selection step on a
local history; `replay_with` also sets the changed file and the answer of the merge-group run listing.

## Preflight Rust target and sccache

The Linux `stable_slot_build_reuse` fixture runs owned fast checks at fixed heads
in fresh numbered slots. It checks an aged build-script output with no cleanup,
production cleanup at the cap, and forced eviction at the old watermark cap.
Set `PG_TEST_STABLE_SLOT_TRACE=1` and pass `-- --nocapture --test-threads=1`
to the test target to capture both heads, the CLI arguments, slot identity,
lease and cache phases, fingerprint reasons, wall time and Linux process-tree
write bytes. The worker-core fixtures cover stale-first reclamation over cap.

A clean persistent fast-check slot advances with an ordinary detached
checkout, preserving timestamps of unchanged files even when Git has stale
index stat data. A slot with tracked edits uses a forced checkout to restore
the requested tree. Owned checks use this snapshot even when the source worktree
changes. Before and after execution, they refuse snapshot entries that Git status
could hide through `assume-unchanged` or `skip-worktree` and report the input path.
The next run recreates a registered checkout with those flags under the same slot lease.
Snapshot verification and child execution both clear inherited repository, worktree and
index overrides before entering a detached checkout.
Fast-check Cargo output uses plain diagnostics for the check log and its parsers.
A loaded-host timeout publishes a red receipt for the checked tree. Lane receipts
retain the pinned base and candidate receipts retain the tested main commit.
Exit 76 tells the caller to retry that head on another host.

Install the repository-pinned cargo-nextest release (see `.github/actions/setup-nextest/action.yml`)
for Rust preflight. Ordinary preflight runs the selected Rust cases using
`rust/.config/nextest.toml` (`preflight --lane`, the push gate, runs formatting and
lints only and still checks that file), including offline worker unit tests
and the spike's replay test when selected. Ordinary preflight also runs workspace
doctests through Cargo. Preflight prints `HUNG <binary>::<test>` for a nextest
`TIMEOUT` and fails the Rust check. The repository and preflight require a
nonempty `# reason:` comment above any nextest timeout override.
The Rust CLI preflight fixtures exercise the real target lease with a stub Cargo.
They check the inherited build settings, checkout toolchain pin, and train CLI
staging before affected tests start.

The hosted `rust-test` jobs reuse the archive's `pg-spawnd` executable once the
test helper verifies that the namespace target is the current shard's private
target. Local checkouts that share a Cargo target keep checkout-specific CLI builds.
The fast-check, dispatch, and foreign-repository integration fixtures use
`NEXTEST_BIN_EXE_plangraph` when a nextest archive is relocated. Fixtures that
read repository files resolve their checkout from the runner's
`CARGO_MANIFEST_DIR`. Plain Cargo test runs can use the paths provided at
compilation.

The fast-check wrapper prints a line of its own once the check program has started. Only a run with that line
counts as a check that ran; a refusal before it, such as a held cache lease, leaves the writer unbuilt.
Fleet fast-check dispatch applies the registry's `env.PATH` to capacity probes
and check commands on remote WSL hosts. The WSL launcher accepts a
colon-separated list of absolute guest directories.

`plangraph postgres-test-source PATH` reads a test's source from stdin and
returns the same Boolean classification used for committed Postgres inventories.
The Rust CLI test passes SQLite and keeper import cases as stdin fixtures.
Landing replay uses `plangraph postgres-test-source REV PATH` to classify the
blob at the pinned revision. Explicit keeper and contract paths skip that read.

The spawner's missing-role regression covers implicit routing and an explicit
leg through the Python admission path. Each refusal allows one registry
projection read and no seat launch.

`tools/preflight.py` runs its Rust family with a private `CARGO_TARGET_DIR`
(`preflight-cargo-*` under `PLANGRAPH_PREFLIGHT_RUN_DIR`, default the parent of
the shared target) so concurrent pushes do not wait on one cargo lock, but only
when `sccache` is on PATH (or `PLANGRAPH_SCCACHE` names it) and the effective `RUSTC_WRAPPER` is sccache (an inherited other wrapper keeps the shared target): a fresh target
without sccache is always cold and exceeds the Rust timeout. Without sccache
preflight prints `rust: shared CARGO_TARGET_DIR (no sccache; ...)` and uses the
shared target (`PLANGRAPH_CARGO_TARGET_DIR`). The private directory is removed
when preflight exits, also after a failed, timed-out or aborted run; a hard kill
(SIGKILL, host crash) can leave one behind, so each run deletes
`preflight-cargo-*` directories older than 12 hours before creating its own.
When free disk there is below `PLANGRAPH_PREFLIGHT_MIN_FREE_GB` (default 20), or
the value is invalid, preflight prints `rust: shared CARGO_TARGET_DIR (...)` and
uses the shared target instead; this never fails the push. With sccache,
`RUSTC_WRAPPER` is set only when not already set, and `SCCACHE_CACHE_SIZE` comes
from `PLANGRAPH_SCCACHE_CACHE_SIZE`, else an inherited `SCCACHE_CACHE_SIZE`,
else 20G. Preflight takes an exclusive cleanup lease around each managed Cargo
compiler invocation. Requests sharing a target wait for the current compiler
and any executable staging to finish before starting.

## Isolation

pytest's tmp_path includes the worker ID. Each worker also gets a private temporary
root for daemon helpers, even when it inherits the controller's TMPDIR. Keeper
Doors binds port zero (the OS reserves the socket); never replace this with fixed
ports or a find-free-then-bind race. PostgreSQL keeper schemas are hashes of absolute
DB paths, so worker-specific paths isolate data in a shared PG database without
requiring per-worker database creation privileges. Supply PG_DSN for live PG checks.
`tests/test_parallel_isolation.py` pins directory/schema separation and simultaneous
live keeper listeners; run it three times with xdist after fixture changes.

The review freshness fixture makes independent commits from a common base and
sets a local `origin/main` ref to exercise clean and conflicting merges.
The overflow fixture uses the Cargo-built spawner and fixed worker memory readings.

[Test fixtures](test-fixtures.md) describes the fixtures that keep a run independent of its host.

## Writing load-independent tests

Use the [profiling skill](../skills/profiling/SKILL.md) to compare heavy code on
the same input and verify that the result stays within the stated tolerance.

A test that passes alone and fails inside a full run on a loaded or shared host
costs every writer a full fast-check run. Measured 2026-11-24 to 2026-11-28 (CI
run attempts and the dell and workstation fast-check logs), these rules each
answer one real failure.

1. No real host reads. A spawner test never reaches the real memory reader, the
   ambient model catalog, the installed `opencode` binary or the host's `systemctl`;
   pin them with a fixture. tests/conftest.py raises "spawner test reached the real
   host memory reader; pin it with the admission_memory fixture"; one train head
   failed 68 tests on it (run 45564794074).
2. Private directories for everything a test writes or locks. Never write under a
   directory that parallel tests or a second process share. Example:
   pg-spawnd/tests/fleet_launch/interrupted.rs:96 (os.replace of
   `$ROOT/guard/<id>.json.tmp` raised FileNotFoundError because two runs shared
   the dir). A module-level cache is shared state too: tests/test_stall_alarms.py
   `test_failing_repo_cached_for_ttl` clears `stall._cache` by hand and fails when
   the order changes.
3. No fixed sleeps and no wall-clock upper bounds. Wait on a condition with a
   generous deadline, or inject the clock. Examples:
   tests/test_spawner_base_fresh.py `test_probe_budget_counts_routing_time_spent_before_the_run_record`
   (`assert 1.82 < 1.8`, five reruns); `test_admission_timeout_fails_original_run_records`
   (`assert 1 > 1` against a 0.3 s watchdog); pg-spawnd/tests/placement_spawn.rs:132
   (`elapsed < 1.0 s`) and :145 (`sleep(1100 ms)`);
   plangraph-cli/src/ci_watch/batch_delivery_tests.rs:228 (`elapsed < 10 s`);
   pg-spawnd/src/evidence_tests.rs:189 (10 s ready wait for two child processes).
   Reconciliation restart tests resolve the daemon binary before spawning
   their stand-ins. A pipe keeps each stand-in alive until the fixture kills
   and reaps it, so a cold build or a busy host cannot expire the live case.
4. Write-then-exec fixtures use `executable_test_support::write_executable`, never
   `fs::write` plus `Command`: a parallel test that forks while the file is open
   for writing makes the exec fail with "Text file busy" (ETXTBSY). Examples:
   plangraph-cli/src/fast_check_target.rs:252 and pg-repo-sync/tests/sync.rs:295.
   `executable_fixtures_use_the_shared_writer` fails the head that forgets it.
   Keep directory-mode exceptions tied to the fixture's current source path and
   the exact mode operations that the fixture needs.
5. Compare paths in canonical form on Windows. `canonicalize` returns `\\?\C:\...`
   there; compare canonicalized to canonicalized or strip the prefix. One
   head failed only on the Windows job (run 46090538048).
6. Tests that share a real resource (a socket path, the Cargo lease, a shared
   target, a fixed port) go into a nextest test group with one slot, or take the
   resource from a private tempdir. Example: pg-spawnd/src/transport_unix.rs:221
   `concurrent_bind_cannot_replace_live_socket` pins an inode number that the
   filesystem reuses after remove and bind.
   The Linux idle-target sweep fixture isolates its process so sibling tests
   cannot recycle descriptors while it scans `/proc/self/fd`.
7. A test that spawns a child process asserts the child's stderr in the failure
   message and has a deadline that scales with load. Example:
   pg-spawnd/tests/mimo_output_cap.rs:46 prints the child's stderr only after the
   child failed under load.
8. Never depend on a download inside a test job. The browser job installs
   Chromium with `playwright install --with-deps` under a 285 s bounded step and
   exits 124 on a cache miss (UI tests in headless Chromium, 16 failed attempts
   in four days); restore the browser from the cache or the runner image.
9. A fixture that runs `plangraph ci select` for a pull request removes
   `GITHUB_STEP_SUMMARY` from the child or points it into the fixture. The command
   appends the jobs the run skips to that file, so an inherited one puts fixture
   output into the summary of the run that is testing it. Example:
   plangraph-cli/tests/ci_select_entry/tree_guards.rs.

Check a new or changed test by running it alone three times and then once next to
a CPU-bound process (`taskset`/`stress`), before the head leaves the writer.

A spawner test that writes a seat policy by hand sets `routed_at` to the clock of
the ports it admits with (the wall clock for `reserve_now`, the fake clock's value
for injected ports); without it the seat is refused as stale.

`rust/test_support/jail.rs` asks whether a bubblewrap jail starts on this host:
where none does, a test that needs one prints why and ends, and in a job that sets
`RUST_ARCHIVE_ROOT` it fails instead.

An integration finding about an unchanged reader is scoped by its pinned reader edge, so
`review_part_credit_attribution_tests` builds integration parts that list only changed files.

## W22 measured evidence (local sandbox)

The live-page gate, export, alert, and setup fixtures run under `cargo test -p plangraph-cli --lib live_page` and `cargo test -p plangraph-cli --lib setup_render` from `rust/`.

## Plan page viewport check

Use `pg-page-check --next-dir DIR --plan FILE --groups FILE --project NAME` on a built SPA and invented data, or `pg-page-check --next-url URL --project NAME` after rollout. CI checks 1600×1000, 1024×768 and 390×844, with a failing result for empty, offscreen or horizontally scrolling graphs. Use `pg-page-check --page FILE [--browser PATH] [--width N --height N] [--no-sandbox] [--timeout-s N]` to check a rendered plan page using the vendored graph libraries built into the checker. The checker accepts both the public CDN addresses and the publisher’s versioned local script addresses. The command defaults to 1600×1000 and reports one line per fault. It uses a private loopback address and waits 60 seconds plus 15 seconds per project, unless `--timeout-s` supplies a different wall-clock limit. A timeout reports the last step reached. Use `--no-sandbox` on a host where Chromium cannot start with its sandbox enabled. Set `PLANGRAPH_BROWSER` to select a browser directly. The checker otherwise looks for Playwright Chromium in `PLAYWRIGHT_BROWSERS_PATH` or in `$HOME/.cache/ms-playwright` when HOME is set and nonempty.

From `rust/`, run `cargo test -p pg-page-check -- --include-ignored` to render the generated snapshot and check 1600×1000, 1024×768, and 390×844. Set `PLANGRAPH_BROWSER_NO_SANDBOX=1` on a host that requires `--no-sandbox`. The check sends clicks and keys through Chromium's DevTools pipe. It exercises compact addresses, table and Activity controls, Back and Forward, visible dependency arrows, and a readable selection after reload.

The checker embeds Cytoscape from `vendor/cytoscape.min.js` and elkjs from `tests/browser/assets/elk.bundled.js`.

## Opt-in bash_guard test placement

The host-local marker `$XDG_CONFIG_HOME/plangraph/pgtest-required` (default
`~/.config/plangraph/pgtest-required`) enables bare-test refusals. Without it,
guard behaviour is unchanged. Unreadable markers count as absent; this change
does not create the marker or install live hooks.
Run `python3 tools/pgtest.py <command>` (or the executable `tools/pgtest.py`):
Linux uses `nice` and `systemd-run` in `agent-tests.slice`, with
`PGTEST_MEMORY_MAX` defaulting to `2G`. Without systemd-run it warns and uses
nice only. Windows assigns the child to a kill-on-close Job Object. Exit codes
pass through. Direct systemd-run commands selecting that slice remain allowed.

Python interpreter option values, Cargo toolchain selectors, and wrapper option
values are skipped before checking the test command; quoted option values are
not commands. An unresolvable home directory counts as an absent marker.

The same guard (always on, no marker) refuses a `cargo` build, check, test, clippy
or run whose target directory resolves inside a main checkout or a
`.claude/worktrees` tree, through every wrapper including `pgtest` and
`env -S`. The resolver tracks the directory, command-local environment and
export attributes. It inspects child scopes separately and checks every known
branch after a conditional. Cargo's target sources are `--target-dir`,
`CARGO_TARGET_DIR`, `--config`, `CARGO_BUILD_TARGET_DIR`, Cargo config files
found from the command directory and `CARGO_HOME`, and finally the resolved
`<workspace>/target` path. The denial names the shared target configured by
`PLANGRAPH_CARGO_TARGET_DIR`, defaulting to `~/.cache/plangraph/cargo-target`. The guard applies the directory selected by
`env -C` or `env --chdir` and by Cargo `-C DIR` or `-CDIR`. It carries shell
assignments that reach Cargo through the environment.
Target values that depend on runtime expansion remain outside the static check.

Git hook callers must not bind tests to their repository. The pre-push gate
passes a clean environment to the selector, which cleans it again for pytest;
the session guard also removes inherited bindings before collection and fixtures.
Each boundary removes Git-advertised local variables, `GIT_CONFIG*` and
`GIT_PREFIX`. Environment-discovery errors stop test launches. Regression tests
use throwaway caller repositories and verify refs, HEAD and config byte for byte.

Rust publish fixtures in `rust/worker-core/src/finalize_publish_tests.rs` create
commits through the production `finalize_publish::git` helper with
`-c user.name=Fixture` and `-c user.email=fixture@example.invalid`. The helper
uses `workspace_resolver::git_command` and strips inherited `GIT_*` identity
variables before running Git, so fixture identity relies on that filtering.
`fixture_has_explicit_isolated_ident` checks the newer fixture commit's author;
it does not assert the committer identity or the older fixture commit's identity.

Caller-repository snapshot fixtures configure `maintenance.auto=false`,
`maintenance.autoDetach=false`, `gc.auto=0` and `gc.autoDetach=false` locally
before their first commit, including the child checkout after Git environment
scrubbing. This prevents commit-triggered detached maintenance from racing a
snapshot. The shared snapshot in `tests/test_preflight_git_env.py` ignores only
Git-internal lock files; it retains metadata/object bytes, modes, symlinks and
working-tree contents. Missing non-lock entries remain mutation evidence.
Mutation probes cover HEAD, refs, index, config, reachable objects, tracked and
untracked worktree files (including worktree files named with a `.lock` suffix).

## Rust keeper fixtures on PostgreSQL

The landing and keeper CLI integration tests use the same disposable PostgreSQL fixture
as Python affected checks. The native runner classifies its local selection in-process using the same criteria as CI. The PostgreSQL CI job supplies its disposable
service through `PLANGRAPH_TEST_PG_DSN`. A local run can discover PostgreSQL
server tools through `PG_BIN` or use an explicitly designated test database
through that variable. When the test interpreter needs a separate directory
for the pinned psycopg package, set `PLANGRAPH_TEST_PG_PYTHONPATH`.
The same service also covers watchdog delivery and hand-run attempt fixtures.
The `inbox_watermark` integration test uses `PLANGRAPH_TEST_PG_DSN` to start a
keeper in a disposable schema. It verifies the public 503 response when either
projection table is missing and checks that reads recover when the table returns.
The Keeper PostgreSQL job runs both part-credit service tests in
`keeper_events`. A missing service fails either test. The general Nextest
`ci` profile leaves these two cases to the PostgreSQL job while keeping the
part-credit dry run.
The same job selects the Keeper spawner lease authorization unit tests and
runs their database scenarios with the disposable service DSN.
The `postgres-fixtures` job runs the batch graph cases in
`keeper_storage_schema`. The runner checks `PLANGRAPH_TEST_PG_DSN` at runtime
and reports those cases as ignored when the setting is absent. To run them
with an authorized test DSN, use
`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_storage_schema keeper_batch_graph::`
from the repository root.
The optimized lock-budget benchmark is opt-in through `-- --ignored` with its
test name and an authorized test DSN.
The routed part-credit test requires both native binaries. It starts the
split route against a disposable checkout and reads both item receipts from
Keeper after restarting the delivery client. It checks each family's exact
contributing runs. A family that requests changes can include passing runs
from other applicable parts, and its receipt must include every dissenting run.
The retry admission test passes a registry of separate disposable Git roots
through the real attempt transition. It covers scoped enrollment, a changed
repository, and the persisted hold when neither checkout is registered.
The routed review fixtures validate their disposable host registries before
starting the daemon. The Keeper fixture inherits the repository's patch ignore
rule from its base commit. Checked split verdict fixtures supply the exact
reviewed head and terminal serving metadata through the harness stream.
The checked owner and routed Keeper fixtures create an owner-only socket
directory within their temporary root. When startup fails, the connection
wait reports the daemon's captured stderr. The fixtures also print it if a
later assertion fails, including Keeper assertions after the daemon stops.

## Replay a Rust test failure

From a clean candidate checkout, capture the affected command with
`plangraph baseline capture-test --base BASE --out CAPTURE -- cargo test ...`.
Use the original Cargo test arguments or the repository's `ci-temporal` wrapper.
Capture writes the suite's streams and receipt to a fresh directory. A zero
exit without a completed passing test fails the capture gate.
The receipt keeps a unit or integration failure's identity when Cargo runs a
doctest phase afterward. The Temporal launcher's own Cargo startup line does
not count as a test target.
The affected worker runner reports each selected case and emits one summary
per Cargo target. A single failure retains its identity when other selected
cases in that target pass.

GitHub retries replace the same shard telemetry and PostgreSQL fixture
artifacts so downloads keep using the established artifact names.

Run `plangraph baseline replay-test --receipt CAPTURE/receipt.json --out REPLAY`
from the same repository and build placement. The comparison records the two
pinned revisions, the original selector and environment, and both observations.
It reports a definitive result only when the original failing test repeats on
the candidate and that package, binary, and test also ran on the base.
Compiler failures and missing Keeper transport leave the comparison
inconclusive. The separate stdout and stderr files retain the diagnostics.

Keeper journal tests use `plangraph ci check-pg-fixture` to detect an absent
`PG_DSN` before opening the journal. The landing-mode fixture passes the
checkout-built train CLI to both the test harness and that check.
The two test steps of the CI job `postgres-fixtures` exercise
cache integrity, anchoring, CLI administration, and the other migrated keeper
contracts against disposable schemas. The keeper placement fixture runs in the
keeper step. The outbox tests run on PostgreSQL. Both steps run the programs of
the `postgres-fixtures-build` archive, or `FIXTURE_TARGETS` compiled in the job;
`ci_merge_policy` pins those commands and that the job starts when the PostgreSQL
shards do, with that build in place of the helper.

Rust integration tests hold the disposable cluster open until the fixture
command exits. When `PLANGRAPH_TEST_PG_DSN` names an authorized database,
missing Python dependencies are errors. Without that setting, tests can skip
when the local PostgreSQL tools or `psycopg` are unavailable.
Without nginx the plan page test of `live_page` prints a `SKIP nginx` line; on a GitHub-hosted runner it fails.
A rule test over `tests.yml` keeps every job that saves a Rust cache from restoring an older one on a push to
`main` ([size of the build caches](ci-base-policy.md#size-of-the-build-caches)).

The `postgres-fixtures` job builds the Keeper and Spawner integration tests and
runs them in its Keeper and Spawner steps, which require the service DSN. The
Spawner step also selects the review-checkout lifecycle case and the worker-core work-copy regressions by
name. The latter cover lock waits, record lifecycle, and cleanup of an unborn
checkout using the service DSN exported as `PLANGRAPH_TEST_WORK_COPY_DSN`.
The shared Python fixture uses
`PG_KEEPER_POLICY_BIN` to pin Keeper policy calls to the checkout-built CLI.

The native PostgreSQL entry runner reads its test inventory from the pinned
Git revision and includes an existing `tests/contract` directory as a suite.
SQLite-only files are excluded from the import-based match. Explicit Keeper
tests still qualify. The compatibility selector calls
`plangraph postgres-test-source` for the same source predicate.

Rust fixtures in relocated test archives resolve checkout files using the
runner's `CARGO_MANIFEST_DIR`. When Nextest supplies a binary path, the
fixture uses it before searching the Cargo build directory.

The native per-item credit fixture uses the shared PostgreSQL test runtime
and requires either an authorized test DSN or local PostgreSQL binaries and
psycopg. It discovers its service port from the daemon ready file.

Fast-check fixtures copy the production commit gate from the test build's
source so synthetic checkouts use the same `GATE_PATHS` table.

## Run a selected test with the writer PostgreSQL fixture

From the test checkout, keep the selected check and its required environment
inside the wrapper. For example, the fixture rehearsal runs this scope.

```sh
plangraph host-sync --run-writer-test-postgres -- cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test inbox_watermark -- --nocapture
```

The wrapper reads the writer-owned mode-0600 assignment, probes the live
database and test interpreter, and serializes selected tests on the host.
It gives the connection to the selected process through its environment,
scrubs connection values from captured output, and returns its exit status.
Do not source the assignment into the writer's global environment. Ordinary
affected runs continue to support their disposable clusters or explicit opt-in
connections.

The writer fixture regressions cover both bootstrap and service launch arguments,
the private socket query, and readiness outcomes from the preflight command.
Native registration gives fixture discovery and probes the remaining admission
time, including each Git lookup of a trusted spec card.

## The list of settings

`cargo test -p plangraph-cli --lib settings_page` holds `configuration/settings-page.toml` against the
repository: it fails when a key of a listed file is missing from the list, and when a configuration,
policy or limits file is neither listed nor excluded. See [the page Settings](settings-page.md).

## The detached HEAD audit tests

`cargo test -p pg-hook --test prod_audit_detached` covers the detached audit that the Git hooks
start. A test that reads a process from `/proc` counts both "not found" and "no such process" as an
ended process: a process can end between the listing and the read.
The gate verdict test in `ci_workflow_rules/shared_helper.rs` runs the gate with the clippy job or the cross check failed, cancelled or skipped and expects a refusal.

## Build-cache experiment

`plangraph build-cache-experiment --source DIR --work DIR --variant NAME[,KEY=VALUE...] --variant ...` builds each variant (environment overrides for `cargo test --no-run --locked` with the `--suite` and `--build-args` packages, so the suite compiles nothing more) cold then warm for `--rounds` rounds in targets numbered inside a folder of the run that is removed at its end (variant names are labels only; settings or arguments that move the target are refused; a build past two hours is a failed sample), with the variant order alternating, and prints wall seconds, process-tree CPU seconds, allocated target bytes, compiler-cache counters, lock wait, exit and test counts per sample. The verdict per variant against `--baseline` (default the first variant) adopts only with complete paired rounds, identical non-empty test results, no new lock wait and a median cold CPU or target-byte reduction of 30 percent or more. Each sample is printed to stderr when finished, the report names the source revision, the toolchain and the arguments, and Linux is the only platform. The command changes no host or CI setting.
