# CI gate

`tests.yml` runs on every pull request to `main`, every push to `main`, a merge queue event and manual dispatch; there is no scheduled run.

An edit confined to the title or description runs the base-pinned commit policy as
`ci-pr-description` in a concurrency group unique to that workflow run. The policy still
reads the edited title and description for Plan-Item coverage. The required `ci-gate` result
and any running tests are preserved. An edit that changes the base follows normal CI,
even when it also updates the title or description. Exact-head CI readers use the
run's metadata marker and its attempt's job names to exclude metadata checks from
test proof and rerun accounting. An unconfirmed run cannot supply green CI evidence.

An ordinary draft `lane/*` run starts only the literal `ci-gate` job. Its
`Draft lane without test proof` step runs without checkout, commit-policy
execution, selected suites, or a `ci-full` status. The run is titled
`Draft lane check <run-id>`. The CI wait, failure watcher, and legacy lander
exclude it only with the exact Actions attempt's successful witness and skipped
suites. A missing or contradictory witness withholds CI evidence. A draft lane
title or description edit still uses `ci-pr-description`, and a base edit takes
the ordinary suites and gate path. A manually imported timing report is outside
this admission check.

The three Temporal CLI consumers share a SHA-pinned cache action keyed by OS, architecture and CLI version; cache misses retain the archive SHA-256 check and retry downloads across a six-minute window.

The `select` job (`tools/ci_select.py`) maps changed paths to the suites `pytest`, `pytest-postgres`, `rust`, `rust-worker`, `rust-spike` and `browser`; `scrub`, `file-size`, `new-code-lang` and `changelog-docs` run on every change. `rust` also starts the native Windows job. Unknown paths, or a change under `.github/`, `requirements-ci.txt`, or `tools/ci_select.py`, run every suite; a docs-only change runs only those four fast jobs and `ci-gate`, except a Rust input under `docs/` (`RUST_INPUTS`, for example `docs/flow-watchdog.md`), which also selects `rust`. A change only under `.github/workflows/` selects `pytest` and `rust`. A draft `lane/*` pull request, and a title or body edit, skip `select` through the `if:` at `tests.yml:36`.

For a same-repository pull request targeting the default branch, `select` first tries to reuse a verified `workflow_dispatch` full run on the exact head and workflow blob (D-7162; it records the run, attempt and blob for `ci-gate`). When that proof is missing or stale, the pull request runs the full suite itself. A manual dispatch is that full run. Outside this reuse scope the full suite runs exactly once, on the merge candidate into `main` (`full_run_required`): a `land/train-*` head or a pull request labelled `ci-full` at merge time (not a `land-part` part), both targeting `main`. Every other event runs the affected selection of its own diff: `batch/*` heads, parts, lanes, the merge queue, and the push to `main`, which selects from `github.event.before` to `github.sha`. The Python jobs then run `tools/affected_tests.py --base <select base>`; the Rust Linux job runs clippy and `cargo test` only for the select output `rust-packages` (changed crates plus the crates that depend on them, from `tools/preflight.py` `rust_commands`), and the Windows job only the listed crates among `pg-spawnd` and `pg-worker-core`. An empty list, on a full run or when a Rust input outside `rust/` changed, tests the whole workspace. `land` accepts a green `workflow_dispatch` full run on the exact head in place of the pull request run's jobs, and records the dispatch's rerun attempts like a pull request run's.

Skill text (`skills/**/*.md` and `skills/<name>/evals/evals.json`) selects only `pytest`, whose affected run picks the skill tests; the skills that Rust embeds keep their Rust jobs, and a skill eval file beside any non-text path runs the full suite. A push to `main` of a merge commit whose first-parent diff (renames split into delete and add) is only skill text and Markdown that no Rust, worker, unit or CI check reads runs the fast jobs only and reports `tested=true` with evidence `text-only merge`; any other path runs the affected selection (D-7122).

On self-hosted Linux runners (`CI_SELF_HOSTED=1` with `CI_LINUX_RUNNER_LABELS`, same condition as `runs-on`), the `rust`, `rust-worker` and `rust-spike` jobs set `CARGO_BUILD_JOBS` to the runner CPU count, build into a `CARGO_TARGET_DIR` and skip the `actions/cache` restore and save. Only a `push` to the default branch uses the persistent dir `$HOME/cargo-target/<repository>/<job>/<hash of the job's Cargo.lock and Cargo.toml files>` (keyed by the slot's OS user, since runners are single-use and the runner name changes every job); every other run, including same-repo pull requests, builds into an empty per-run dir under `RUNNER_TEMP`, so a pull request cannot plant artifacts that later main builds execute. The job's `CARGO_BUILD_JOBS` and `CARGO_TARGET_DIR` come only from `$GITHUB_ENV` steps (self-hosted or hosted), never from job-level `env`. The fork exclusion in the gate is expression-only and a fork pull request runs the workflow from its own merge commit, so it relies on the repository setting "Require approval for all outside collaborators' workflow runs" being on. `RUST_TEST_THREADS` is set to 8 there to avoid launch-test flakes on many-CPU runners. Directories of older hashes are deleted first, then the job's directory is deleted when it exceeds `vars.CI_CARGO_TARGET_CAP_GB` (default 40 GB; a non-numeric value counts as 40). `PG_JAIL_BIN` and the admission-guard target follow `CARGO_TARGET_DIR`. Hosted runners keep `CARGO_BUILD_JOBS=4` and the cache unchanged.

The `ci-gate` job fails if any selected suite failed, was skipped, or was cancelled.

A non-doc change satisfies the changelog check with a new or edited direct-child `changelog.d/<ITEM-KEY>.md` fragment that adds an entry line against the merge-base (excluding README.md). Ordinary PRs must not edit `CHANGELOG.md`, even for docs-only changes or with a skip trailer. `tools/changelog_fold.py` folds fragments in a release commit recognized by a nonempty `Release: <version or description>` trailer in its final trailer paragraph. CI and the Rust writer gate check each commit, including merge-resolution edits.

Branch protection on `main` requires only the `ci-gate` check — no review requirement, admins not enforced. Rollback: delete the protection.

A `Commit trailers` step (`tools/ci_commit_gate.py`) checks each PR commit for a non-Claude `Writer:` trailer — the Writer may name a Claude model only as `claude-<model> <run|session|uuid id> [(note)]` (shape-only check; `claude-<model>` and the run-hex id are lowercase only, a uuid may be any case; the optional note is one parenthesised span that may not contain `)` (so no nested parens), a newline, or a second `Writer:` marker in any case) — and a `Test-Removal:` trailer when tests are removed. Exempt shas are listed in `tools/ci_commit_exempt.txt`.

## Where CI time goes

Measured from the 485 runs of `tests.yml` created 2026-11-21 00:07Z to 2026-11-28 03:15Z (GitHub API runs 44841710542 to 46101977982, job rows per run; wall = run start to last update). Every job ran on a GitHub-hosted runner (`ubuntu-24.04` 7196 jobs, `windows-latest` 459): the repository variables `CI_SELF_HOSTED`, `CI_SELF_HOSTED_WIN` and `LAND_CREATOR_ID` are unset on 2026-11-28 (only the two `*_LABELS` variables exist), so the self-hosted paragraph below and the `tested-ff` push shortcut in `ci_select.py` do not apply today.

| Event | Runs | Median wall | p90 wall | Job-minutes | Share of full job set |
|---|---|---|---|---|---|
| pull_request | 402 | 15.4 min | 23.6 min | 32168 | 324 of 402 ran 14 or more jobs |
| push (main) | 67 | 15.2 min | 20.1 min | 6984 | 67 of 67 full |
| schedule | 7 | 15.8 min | 17.8 min | 684 | 7 of 7 full |
| workflow_dispatch | 9 | 14.1 min | 26.7 min | 928 | 9 of 9 full |

Total 40764 job-minutes. Queue wait is small (median 0.05 min from run creation to first job start, p90 0.87 min); wall time is run time. Pull request outcome: 204 success, 118 failure, 79 cancelled (20 percent, 1725 job-minutes in cancelled jobs), 25 runs are reruns (attempt above 1).

Top jobs by total minutes (median / p90 minutes per run):

| Job | Job-minutes | Median | p90 |
|---|---|---|---|
| Rust workspace on Linux | 6682 | 13.9 | 20.4 |
| Rust spawner and worker core tests on Windows | 5157 | 11.8 | 17.1 |
| Rust worker crate | 4522 | 11.1 | 15.7 |
| Python SQLite keeper, 3 shards | 12489 | 9.5 | 13.8 |
| Python Postgres keeper, 3 shards | 9018 | 5.9 to 7.6 | 10.5 |

The Python jobs (SQLite plus Postgres, six shards) are 53 percent of all minutes, the three Rust jobs 40 percent. The critical path of a full run is the Rust Linux job (14 min), so shards do not shorten the wall time.

Duplicate and wasted work:

- Landing trains: 148 `land/*` pull request runs (27 percent of minutes): 60 success (6051 min), 39 failure (3641 min), 49 cancelled (1419 min). Only 41 percent of train runs end green.
- Every merge repeats the train's full run on the push to `main`: 67 pushes, 6984 job-minutes (17 percent of all), median 99.5 job-minutes each, about 2 minutes of them in the fast jobs. Pushes per day: 3 to 16.
- Non-draft `lane/*` pull requests: 157 of 179 runs ran 14 or more jobs (88 percent), 15284 minutes. A changed `src/`, `tools/` or `tests/` path selects both Python suites, and any `rust/` path selects both Python suites too, so an affected selection is near the full set.
- Windows runs on 496 job rows (5157 minutes, 13 percent): it follows `rust`, so every `rust/` and Rust-input path pays 12 minutes.
- Repeat runs: 356 distinct pull request head shas, 37 of them with more than one run (46 extra runs, 11 percent); 255 branches averaged 1.58 runs, 26 branches ran three or more.
- Failed runs: 118 of 402 pull request runs (29 percent); `ci-gate` is the failing job in 130 job rows, behind it the Postgres shards (55), Rust Linux (48), Windows (41) and the SQLite shards (97).

Selection check (`python3 tools/ci_select.py select --files ...`): `docs/` and `*.md` select nothing, except the Rust inputs in `RUST_INPUTS` (`docs/flow-watchdog.md` selects `rust`); `skills/*/SKILL.md` selects `pytest`, plus `rust` for a skill that Rust embeds (`skills/batch-writer/SKILL.md`); `skills/*/evals/evals.json` alone selects `pytest`, and every suite with `full=true` beside a non-text path (D-7122); `tools/ci_select.py` selects every suite; `rust/plangraph-cli/**` selects `pytest`, `pytest-postgres` and `rust` (and Windows); `src/plangraph/**` or `tests/**` selects `pytest` and `pytest-postgres`.

### Closing note for CI-CANCELLED-RUNS-BY-CAUSE

GitHub Actions returned 42 cancelled `land/*` runs across 13 branches for the
query starting at 2026-11-21 19:00 UTC. All 42 were pull request runs. The
evidence points to 31 replacements after a newer push, nine replacements on
the same head, one cancellation by a user, and one likely job timeout. The
counts in this note use a different time window from the CI cost report above.

Run the following query with `OWNER/REPO` set to the repository. Each row in the
table represents a matching run and its latest attempt.

```sh
gh api --paginate -X GET repos/OWNER/REPO/actions/runs \
  -f status=cancelled -f created='>=2026-11-21T19:00:00Z' -F per_page=100 \
  --jq '.workflow_runs[] | select(.head_branch | startswith("land/"))'
```

The comparison used 130 `land/*` runs through 2026-11-26 00:00 UTC, 42
repository activity records, and annotations for 308 cancelled or timed-out
jobs. The 18 earlier attempts visible in the comparison window ended in
failure. For a newer push, the branch activity connects the cancelled head to
the replacement run's head. Some annotations identify only the concurrency
group, so the replacement is inferred by comparing the related runs. The
cancellation column uses the relevant job's completion time when available
and the run's last update for queued runs with no jobs. A logged cancellation
step provides a more precise time when available. All times are UTC.

The confirmed user cancellation and the same-head replacements are evidence for
the follow-up item `plangraph:CI-NON-PUSH-CANCELLATIONS`. The timeout on run
45385108859 remains an inference from the job timing and historical workflow.

| Run | Event | Attempt | Head commit | Branch | Created | Cancellation observation | Cause | Evidence |
| --- | --- | ---: | --- | --- | --- | --- | --- | --- |
| [44953045584](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953045584) | pull_request | 1 | `8ea416048e73770f932b29dce7cad69a7d3d4ed5` | `land/train-20261121-8b` | 2026-11-21T21:43:52Z | 2026-11-21T21:53:33Z ([job 136995047128](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953045584/job/136995047128)) | Newer push | Push activity 51314574778 at 2026-11-21T21:52:12Z matches [44953856110](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953856110). Concurrency annotation in [job 136995047128](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953045584/job/136995047128). Attribution inferred. |
| [44953854663](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953854663) | pull_request | 1 | `8ea416048e73770f932b29dce7cad69a7d3d4ed5` | `land/train-20261121-8b` | 2026-11-21T21:53:20Z | 2026-11-21T21:53:23Z (run update) | Newer push | Push activity 51314574778 at 2026-11-21T21:52:12Z matches [44953856110](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953856110). Queued run had no jobs. Attribution inferred. |
| [44953856110](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953856110) | pull_request | 1 | `afcfd60d347f8e0b5d90e2c8f71cb4d851838e01` | `land/train-20261121-8b` | 2026-11-21T21:53:21Z | 2026-11-21T22:02:54Z ([job 136997802259](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953856110/job/136997802259)) | Newer push | Push activity 51315328815 at 2026-11-21T22:02:06Z matches [44954649960](https://github.com/Ch3fUlrich/plangraph/actions/runs/44954649960). Concurrency annotation in [job 136997802259](https://github.com/Ch3fUlrich/plangraph/actions/runs/44953856110/job/136997802259). Attribution inferred. |
| [44954648287](https://github.com/Ch3fUlrich/plangraph/actions/runs/44954648287) | pull_request | 1 | `afcfd60d347f8e0b5d90e2c8f71cb4d851838e01` | `land/train-20261121-8b` | 2026-11-21T22:02:43Z | 2026-11-21T22:02:45Z (run update) | Newer push | Push activity 51315328815 at 2026-11-21T22:02:06Z matches [44954649960](https://github.com/Ch3fUlrich/plangraph/actions/runs/44954649960). Queued run had no jobs. Attribution inferred. |
| [44973875711](https://github.com/Ch3fUlrich/plangraph/actions/runs/44973875711) | pull_request | 1 | `b627322e2a2aba4a39e12bda238968866c9c6f38` | `land/train-20261121-9` | 2026-11-22T01:58:09Z | 2026-11-22T01:58:10Z ([job 137059321544](https://github.com/Ch3fUlrich/plangraph/actions/runs/44973875711/job/137059321544)) | Newer push | Push activity 51331894376 at 2026-11-22T01:56:59Z matches [44973876528](https://github.com/Ch3fUlrich/plangraph/actions/runs/44973876528). Concurrency annotation in [job 137059321544](https://github.com/Ch3fUlrich/plangraph/actions/runs/44973875711/job/137059321544). Attribution inferred. |
| [44982808388](https://github.com/Ch3fUlrich/plangraph/actions/runs/44982808388) | pull_request | 1 | `06ce16c763d71b00e9e664982d077c7eba6b93ab` | `land/train-20261121-9` | 2026-11-22T03:56:00Z | 2026-11-22T03:56:00Z ([job 137086809028](https://github.com/Ch3fUlrich/plangraph/actions/runs/44982808388/job/137086809028)) | Newer push | Push activity 51339653664 at 2026-11-22T03:55:35Z matches [44982808928](https://github.com/Ch3fUlrich/plangraph/actions/runs/44982808928). Concurrency annotation in [job 137086809028](https://github.com/Ch3fUlrich/plangraph/actions/runs/44982808388/job/137086809028). Attribution inferred. |
| [44982808928](https://github.com/Ch3fUlrich/plangraph/actions/runs/44982808928) | pull_request | 1 | `16d5f979dabcc0509391d7afdfbf8108cdf6dffa` | `land/train-20261121-9` | 2026-11-22T03:56:00Z | 2026-11-22T04:01:00Z ([job 137086997687](https://github.com/Ch3fUlrich/plangraph/actions/runs/44982808928/job/137086997687)) | New same-head PR run | [44983151396](https://github.com/Ch3fUlrich/plangraph/actions/runs/44983151396) started on the same head. Concurrency annotation in [job 137086997687](https://github.com/Ch3fUlrich/plangraph/actions/runs/44982808928/job/137086997687). Attribution inferred. |
| [44985858180](https://github.com/Ch3fUlrich/plangraph/actions/runs/44985858180) | pull_request | 1 | `16d5f979dabcc0509391d7afdfbf8108cdf6dffa` | `land/train-20261121-9` | 2026-11-22T04:37:15Z | 2026-11-22T04:37:16Z ([job 137096134041](https://github.com/Ch3fUlrich/plangraph/actions/runs/44985858180/job/137096134041)) | Newer push | Push activity 51342248884 at 2026-11-22T04:35:59Z matches [44985858931](https://github.com/Ch3fUlrich/plangraph/actions/runs/44985858931). Concurrency annotation in [job 137096134041](https://github.com/Ch3fUlrich/plangraph/actions/runs/44985858180/job/137096134041). Attribution inferred. |
| [44985858931](https://github.com/Ch3fUlrich/plangraph/actions/runs/44985858931) | pull_request | 1 | `d70cb1c78f1dcc626e2b99ca6da466499c07f617` | `land/train-20261121-9` | 2026-11-22T04:37:15Z | 2026-11-22T04:57:46Z ([job 137096377836](https://github.com/Ch3fUlrich/plangraph/actions/runs/44985858931/job/137096377836)) | Newer push | Push activity 51343597542 at 2026-11-22T04:57:30Z matches [44987287430](https://github.com/Ch3fUlrich/plangraph/actions/runs/44987287430). Concurrency annotation in [job 137096377836](https://github.com/Ch3fUlrich/plangraph/actions/runs/44985858931/job/137096377836). Attribution inferred. |
| [44987286714](https://github.com/Ch3fUlrich/plangraph/actions/runs/44987286714) | pull_request | 1 | `d70cb1c78f1dcc626e2b99ca6da466499c07f617` | `land/train-20261121-9` | 2026-11-22T04:57:34Z | 2026-11-22T04:57:35Z (run update) | Newer push | Push activity 51343597542 at 2026-11-22T04:57:30Z matches [44987287430](https://github.com/Ch3fUlrich/plangraph/actions/runs/44987287430). Queued run had no jobs. Attribution inferred. |
| [44991308840](https://github.com/Ch3fUlrich/plangraph/actions/runs/44991308840) | pull_request | 1 | `11e2a509dddfc7bd02400011d3210e244dcdc0e1` | `land/train-20261121-9` | 2026-11-22T05:53:15Z | 2026-11-22T05:53:16Z ([job 137112747030](https://github.com/Ch3fUlrich/plangraph/actions/runs/44991308840/job/137112747030)) | Newer push | Push activity 51347145716 at 2026-11-22T05:53:11Z matches [44991310118](https://github.com/Ch3fUlrich/plangraph/actions/runs/44991310118). Concurrency annotation in [job 137112747030](https://github.com/Ch3fUlrich/plangraph/actions/runs/44991308840/job/137112747030). Attribution inferred. |
| [44991310118](https://github.com/Ch3fUlrich/plangraph/actions/runs/44991310118) | pull_request | 1 | `5577564191299d59e3064354436ed4ce0c16c033` | `land/train-20261121-9` | 2026-11-22T05:53:16Z | 2026-11-22T05:55:09Z ([job 137112958202](https://github.com/Ch3fUlrich/plangraph/actions/runs/44991310118/job/137112958202)) | New same-head PR run | [44991432390](https://github.com/Ch3fUlrich/plangraph/actions/runs/44991432390) started on the same head. Concurrency annotation in [job 137112958202](https://github.com/Ch3fUlrich/plangraph/actions/runs/44991310118/job/137112958202). Attribution inferred. |
| [44993595592](https://github.com/Ch3fUlrich/plangraph/actions/runs/44993595592) | pull_request | 1 | `5577564191299d59e3064354436ed4ce0c16c033` | `land/train-20261121-9` | 2026-11-22T06:24:44Z | 2026-11-22T06:24:46Z ([job 137119779284](https://github.com/Ch3fUlrich/plangraph/actions/runs/44993595592/job/137119779284)) | Newer push | Push activity 51349194792 at 2026-11-22T06:24:41Z matches [44993596373](https://github.com/Ch3fUlrich/plangraph/actions/runs/44993596373). Concurrency annotation in [job 137119779284](https://github.com/Ch3fUlrich/plangraph/actions/runs/44993595592/job/137119779284). Attribution inferred. |
| [44993596373](https://github.com/Ch3fUlrich/plangraph/actions/runs/44993596373) | pull_request | 1 | `78a4e3e7d7ed75293d236e7cb5acc5ccc1ddb49d` | `land/train-20261121-9` | 2026-11-22T06:24:45Z | 2026-11-22T06:24:58Z (run update) | New same-head PR run | [44993609936](https://github.com/Ch3fUlrich/plangraph/actions/runs/44993609936) started on the same head. Queued run had no jobs. Attribution inferred. |
| [44999332806](https://github.com/Ch3fUlrich/plangraph/actions/runs/44999332806) | pull_request | 1 | `78a4e3e7d7ed75293d236e7cb5acc5ccc1ddb49d` | `land/train-20261121-9` | 2026-11-22T07:40:57Z | 2026-11-22T07:40:59Z ([job 137137183165](https://github.com/Ch3fUlrich/plangraph/actions/runs/44999332806/job/137137183165)) | Newer push | Push activity 51354162647 at 2026-11-22T07:40:54Z matches [44999334184](https://github.com/Ch3fUlrich/plangraph/actions/runs/44999334184). Concurrency annotation in [job 137137183165](https://github.com/Ch3fUlrich/plangraph/actions/runs/44999332806/job/137137183165). Attribution inferred. |
| [45001451789](https://github.com/Ch3fUlrich/plangraph/actions/runs/45001451789) | pull_request | 1 | `1a004a13308e6c75097c8303c6c0bb08e162a8e2` | `land/train-20261121-9` | 2026-11-22T08:09:08Z | 2026-11-22T08:09:10Z ([job 137143678356](https://github.com/Ch3fUlrich/plangraph/actions/runs/45001451789/job/137143678356)) | Newer push | Push activity 51356063713 at 2026-11-22T08:09:04Z matches [45001452641](https://github.com/Ch3fUlrich/plangraph/actions/runs/45001452641). Concurrency annotation in [job 137143678356](https://github.com/Ch3fUlrich/plangraph/actions/runs/45001451789/job/137143678356). Attribution inferred. |
| [45012565732](https://github.com/Ch3fUlrich/plangraph/actions/runs/45012565732) | pull_request | 1 | `e7831129acbcd3a9becfb759b5370076cd74e0cb` | `land/train-20261122-10` | 2026-11-22T10:27:59Z | 2026-11-22T10:28:01Z ([job 137177885131](https://github.com/Ch3fUlrich/plangraph/actions/runs/45012565732/job/137177885131)) | Newer push | Push activity 51365937651 at 2026-11-22T10:27:56Z matches [45012567367](https://github.com/Ch3fUlrich/plangraph/actions/runs/45012567367). Concurrency annotation in [job 137177885131](https://github.com/Ch3fUlrich/plangraph/actions/runs/45012565732/job/137177885131). Attribution inferred. |
| [45014554437](https://github.com/Ch3fUlrich/plangraph/actions/runs/45014554437) | pull_request | 1 | `542a07d68f8b0bfc94bd2e85577e242dfdc7c267` | `land/train-20261122-10` | 2026-11-22T10:52:46Z | 2026-11-22T10:52:47Z ([job 137183959216](https://github.com/Ch3fUlrich/plangraph/actions/runs/45014554437/job/137183959216)) | Newer push | Push activity 51367752239 at 2026-11-22T10:52:43Z matches [45014555195](https://github.com/Ch3fUlrich/plangraph/actions/runs/45014555195). Concurrency annotation in [job 137183959216](https://github.com/Ch3fUlrich/plangraph/actions/runs/45014554437/job/137183959216). Attribution inferred. |
| [45017811956](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017811956) | pull_request | 1 | `6bc1d67b0e917b2ecb4f22dc7b85d05d29bd1d35` | `land/train-20261122-10` | 2026-11-22T11:32:16Z | 2026-11-22T11:32:17Z ([job 137193817329](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017811956/job/137193817329)) | Newer push | Push activity 51370722000 at 2026-11-22T11:32:12Z matches [45017812797](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017812797). Concurrency annotation in [job 137193817329](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017811956/job/137193817329). Attribution inferred. |
| [45017812797](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017812797) | pull_request | 1 | `8957f3162d5f76ff1098b6fa68b96383fd561126` | `land/train-20261122-10` | 2026-11-22T11:32:17Z | 2026-11-22T11:34:00Z ([job 137194076832](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017812797/job/137194076832)) | New same-head PR run | [45017948062](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017948062) started on the same head. Concurrency annotation in [job 137194076832](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017812797/job/137194076832). Attribution inferred. |
| [45017948062](https://github.com/Ch3fUlrich/plangraph/actions/runs/45017948062) | pull_request | 1 | `8957f3162d5f76ff1098b6fa68b96383fd561126` | `land/train-20261122-10` | 2026-11-22T11:33:57Z | 2026-11-22T11:54:50Z (run update) | Newer push | Push activity 51372371431 at 2026-11-22T11:53:59Z matches [45019561304](https://github.com/Ch3fUlrich/plangraph/actions/runs/45019561304). Queued run had no jobs. Attribution inferred. |
| [45019559552](https://github.com/Ch3fUlrich/plangraph/actions/runs/45019559552) | pull_request | 1 | `8957f3162d5f76ff1098b6fa68b96383fd561126` | `land/train-20261122-10` | 2026-11-22T11:54:03Z | 2026-11-22T11:54:05Z (run update) | Newer push | Push activity 51372371431 at 2026-11-22T11:53:59Z matches [45019561304](https://github.com/Ch3fUlrich/plangraph/actions/runs/45019561304). Queued run had no jobs. Attribution inferred. |
| [45035566659](https://github.com/Ch3fUlrich/plangraph/actions/runs/45035566659) | pull_request | 1 | `fa6ff049c2555319f442991c3e18d9af10264203` | `land/train-20261122-11` | 2026-11-22T14:56:57Z | 2026-11-22T14:56:59Z ([job 137248438076](https://github.com/Ch3fUlrich/plangraph/actions/runs/45035566659/job/137248438076)) | Newer push | Push activity 51387365805 at 2026-11-22T14:56:54Z matches [45035567759](https://github.com/Ch3fUlrich/plangraph/actions/runs/45035567759). Concurrency annotation in [job 137248438076](https://github.com/Ch3fUlrich/plangraph/actions/runs/45035566659/job/137248438076). Attribution inferred. |
| [45037550746](https://github.com/Ch3fUlrich/plangraph/actions/runs/45037550746) | pull_request | 1 | `26de3856192a26dbd57f1d317eca54730d162003` | `land/train-20261122-11` | 2026-11-22T15:18:18Z | 2026-11-22T15:18:19Z ([job 137254552471](https://github.com/Ch3fUlrich/plangraph/actions/runs/45037550746/job/137254552471)) | Newer push | Push activity 51389217475 at 2026-11-22T15:18:14Z matches [45037552042](https://github.com/Ch3fUlrich/plangraph/actions/runs/45037552042). Concurrency annotation in [job 137254552471](https://github.com/Ch3fUlrich/plangraph/actions/runs/45037550746/job/137254552471). Attribution inferred. |
| [45040594797](https://github.com/Ch3fUlrich/plangraph/actions/runs/45040594797) | pull_request | 1 | `7e3cf0432e55f7692dda5ded1a2b53bf2410273f` | `land/train-20261122-11` | 2026-11-22T15:51:27Z | 2026-11-22T15:51:28Z ([job 137263935823](https://github.com/Ch3fUlrich/plangraph/actions/runs/45040594797/job/137263935823)) | Newer push | Push activity 51392044009 at 2026-11-22T15:51:22Z matches [45040596549](https://github.com/Ch3fUlrich/plangraph/actions/runs/45040596549). Concurrency annotation in [job 137263935823](https://github.com/Ch3fUlrich/plangraph/actions/runs/45040594797/job/137263935823). Attribution inferred. |
| [45040596549](https://github.com/Ch3fUlrich/plangraph/actions/runs/45040596549) | pull_request | 1 | `ce2928e8d20407f1744c022ffe57ef6cac8f734b` | `land/train-20261122-11` | 2026-11-22T15:51:28Z | 2026-11-22T15:54:04Z ([job 137264202635](https://github.com/Ch3fUlrich/plangraph/actions/runs/45040596549/job/137264202635)) | New same-head PR run | [45040822086](https://github.com/Ch3fUlrich/plangraph/actions/runs/45040822086) started on the same head. Concurrency annotation in [job 137264202635](https://github.com/Ch3fUlrich/plangraph/actions/runs/45040596549/job/137264202635). Attribution inferred. |
| [45052513651](https://github.com/Ch3fUlrich/plangraph/actions/runs/45052513651) | pull_request | 1 | `ce2928e8d20407f1744c022ffe57ef6cac8f734b` | `land/train-20261122-11` | 2026-11-22T17:59:47Z | 2026-11-22T17:59:49Z ([job 137300568900](https://github.com/Ch3fUlrich/plangraph/actions/runs/45052513651/job/137300568900)) | Newer push | Push activity 51403053554 at 2026-11-22T17:59:44Z matches [45052515578](https://github.com/Ch3fUlrich/plangraph/actions/runs/45052515578). Concurrency annotation in [job 137300568900](https://github.com/Ch3fUlrich/plangraph/actions/runs/45052513651/job/137300568900). Attribution inferred. |
| [45075114420](https://github.com/Ch3fUlrich/plangraph/actions/runs/45075114420) | pull_request | 1 | `24ee0b974748d91a000d241734e6ab596bd3b3f8` | `land/train-20261122-12` | 2026-11-22T21:59:21Z | 2026-11-22T22:12:05Z ([job 137370613836](https://github.com/Ch3fUlrich/plangraph/actions/runs/45075114420/job/137370613836)) | Newer push | Push activity 51424336230 at 2026-11-22T22:11:49Z matches [45076351583](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076351583). Concurrency annotation in [job 137370613836](https://github.com/Ch3fUlrich/plangraph/actions/runs/45075114420/job/137370613836). Attribution inferred. |
| [45076350282](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076350282) | pull_request | 1 | `24ee0b974748d91a000d241734e6ab596bd3b3f8` | `land/train-20261122-12` | 2026-11-22T22:11:53Z | 2026-11-22T22:11:55Z (run update) | Newer push | Push activity 51424336230 at 2026-11-22T22:11:49Z matches [45076351583](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076351583). Queued run had no jobs. Attribution inferred. |
| [45076351583](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076351583) | pull_request | 1 | `8e18cac1d21272e63de99624a181524d01c8838a` | `land/train-20261122-12` | 2026-11-22T22:11:54Z | 2026-11-22T22:18:44Z ([job 137374654474](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076351583/job/137374654474)) | Newer push | Push activity 51424881626 at 2026-11-22T22:18:30Z matches [45076988757](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076988757). Concurrency annotation in [job 137374654474](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076351583/job/137374654474). Attribution inferred. |
| [45076986516](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076986516) | pull_request | 1 | `8e18cac1d21272e63de99624a181524d01c8838a` | `land/train-20261122-12` | 2026-11-22T22:18:34Z | 2026-11-22T22:18:37Z (run update) | Newer push | Push activity 51424881626 at 2026-11-22T22:18:30Z matches [45076988757](https://github.com/Ch3fUlrich/plangraph/actions/runs/45076988757). Queued run had no jobs. Attribution inferred. |
| [45080471517](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080471517) | pull_request | 1 | `94689d1c794b1ea8c243ce7af14ae5f62ada8394` | `land/train-20261122-12` | 2026-11-22T22:56:23Z | 2026-11-22T22:56:25Z ([job 137387260474](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080471517/job/137387260474)) | Newer push | Push activity 51427866250 at 2026-11-22T22:56:19Z matches [45080473403](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080473403). Concurrency annotation in [job 137387260474](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080471517/job/137387260474). Attribution inferred. |
| [45080473403](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080473403) | pull_request | 1 | `970ca0e832c9cce6768b67a5d8a320040dc466b2` | `land/train-20261122-12` | 2026-11-22T22:56:24Z | 2026-11-22T22:56:39Z (run update) | New same-head PR run | [45080492526](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080492526) started on the same head. Queued run had no jobs. Attribution inferred. |
| [45080492526](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080492526) | pull_request | 1 | `970ca0e832c9cce6768b67a5d8a320040dc466b2` | `land/train-20261122-12` | 2026-11-22T22:56:38Z | 2026-11-22T23:07:24Z ([job 137387522111](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080492526/job/137387522111)) | Newer push | Push activity 51428758217 at 2026-11-22T23:07:15Z matches [45081496720](https://github.com/Ch3fUlrich/plangraph/actions/runs/45081496720). Concurrency annotation in [job 137387522111](https://github.com/Ch3fUlrich/plangraph/actions/runs/45080492526/job/137387522111). Attribution inferred. |
| [45161902544](https://github.com/Ch3fUlrich/plangraph/actions/runs/45161902544) | pull_request | 1 | `11db4f3286667c66bb8a5d798a0d9cc7b4154c3c` | `land/train-20261123-17` | 2026-11-23T11:05:06Z | 2026-11-23T11:13:20Z ([job 137649286556](https://github.com/Ch3fUlrich/plangraph/actions/runs/45161902544/job/137649286556)) | Newer push | Push activity 51493816891 at 2026-11-23T11:13:04Z matches [45163165185](https://github.com/Ch3fUlrich/plangraph/actions/runs/45163165185). Concurrency annotation in [job 137649286556](https://github.com/Ch3fUlrich/plangraph/actions/runs/45161902544/job/137649286556). Attribution inferred. |
| [45224575341](https://github.com/Ch3fUlrich/plangraph/actions/runs/45224575341) | pull_request | 1 | `fb58d3de88855c017fe01cc437e409f529d7dc46` | `land/train-20261123-20b` | 2026-11-23T17:09:45Z | 2026-11-23T17:09:56Z ([job 137867517826](https://github.com/Ch3fUlrich/plangraph/actions/runs/45224575341/job/137867517826)) | New same-head PR run | [45224606941](https://github.com/Ch3fUlrich/plangraph/actions/runs/45224606941) started on the same head. Concurrency annotation in [job 137867517826](https://github.com/Ch3fUlrich/plangraph/actions/runs/45224575341/job/137867517826). Attribution inferred. |
| [45374976754](https://github.com/Ch3fUlrich/plangraph/actions/runs/45374976754) | pull_request | 1 | `508e7350b41ed0904a69a2353083586b4680da99` | `land/train-20261124-36` | 2026-11-24T10:27:32Z | 2026-11-24T10:37:36Z ([job 138378756110](https://github.com/Ch3fUlrich/plangraph/actions/runs/45374976754/job/138378756110)) | User cancellation | GitHub identifies a cancelling user in [job 138378756110](https://github.com/Ch3fUlrich/plangraph/actions/runs/45374976754/job/138378756110). |
| [45385108859](https://github.com/Ch3fUlrich/plangraph/actions/runs/45385108859) | pull_request | 1 | `7ae3375a8e4a6b32f26b90324f589efcdeaf951b` | `land/train-20261124-40` | 2026-11-24T11:32:27Z | 2026-11-24T12:18:04Z (cancelled step of [job 138414024919](https://github.com/Ch3fUlrich/plangraph/actions/runs/45385108859/job/138414024919)) | Job timeout (likely) | The sole cancelled Windows job [job 138414024919](https://github.com/Ch3fUlrich/plangraph/actions/runs/45385108859/job/138414024919) began setup at 11:33:05Z. Its active step was cancelled at 12:18:04Z, 44m 59s later. The workflow at this head sets a [45-minute job limit](https://github.com/Ch3fUlrich/plangraph/blob/7ae3375a8e4a6b32f26b90324f589efcdeaf951b/.github/workflows/tests.yml#L572). GitHub logged a generic cancellation and the branch had no replacement run. |
| [45492431938](https://github.com/Ch3fUlrich/plangraph/actions/runs/45492431938) | pull_request | 1 | `8bb93f4bc942bc66debde6e346575dc1c0570779` | `land/train-20261124-48` | 2026-11-24T21:34:16Z | 2026-11-24T21:34:27Z ([job 138793982652](https://github.com/Ch3fUlrich/plangraph/actions/runs/45492431938/job/138793982652)) | New same-head PR run | [45492456573](https://github.com/Ch3fUlrich/plangraph/actions/runs/45492456573) started on the same head. Concurrency annotation in [job 138793982652](https://github.com/Ch3fUlrich/plangraph/actions/runs/45492431938/job/138793982652). Attribution inferred. |
| [45564794074](https://github.com/Ch3fUlrich/plangraph/actions/runs/45564794074) | pull_request | 2 | `b4d9b0bb71963b0d88f3e2df6c7d0ab49c6372db` | `land/train-20261125-67` | 2026-11-25T07:00:28Z | 2026-11-25T07:22:54Z ([job 139045497338](https://github.com/Ch3fUlrich/plangraph/actions/runs/45564794074/job/139045497338)) | Newer push | Push activity 51783183426 at 2026-11-25T07:22:45Z matches [45567672699](https://github.com/Ch3fUlrich/plangraph/actions/runs/45567672699). Concurrency annotation in [job 139045497338](https://github.com/Ch3fUlrich/plangraph/actions/runs/45564794074/job/139045497338). Attribution inferred. |
| [45607390874](https://github.com/Ch3fUlrich/plangraph/actions/runs/45607390874) | pull_request | 1 | `26e0dd5269647e03ef6a1aef73c0fbbce8f54906` | `land/train-20261125-chatgpt-5` | 2026-11-25T11:45:30Z | 2026-11-25T11:45:38Z ([job 139181686345](https://github.com/Ch3fUlrich/plangraph/actions/runs/45607390874/job/139181686345)) | New same-head PR run | [45607401404](https://github.com/Ch3fUlrich/plangraph/actions/runs/45607401404) started on the same head. Concurrency annotation in [job 139181686345](https://github.com/Ch3fUlrich/plangraph/actions/runs/45607390874/job/139181686345). Attribution inferred. |
| [45651729679](https://github.com/Ch3fUlrich/plangraph/actions/runs/45651729679) | pull_request | 1 | `17aaebbcc6c35cc5358989a669858c81c1a9237a` | `land/train-20261125-chatgpt-deploy-spawn-bus` | 2026-11-25T16:11:57Z | 2026-11-25T16:22:41Z ([job 139337794780](https://github.com/Ch3fUlrich/plangraph/actions/runs/45651729679/job/139337794780)) | Newer push | Push activity 51847870978 at 2026-11-25T16:22:24Z matches [45653142992](https://github.com/Ch3fUlrich/plangraph/actions/runs/45653142992). Concurrency annotation in [job 139337794780](https://github.com/Ch3fUlrich/plangraph/actions/runs/45651729679/job/139337794780). Attribution inferred. |

## Known limits of the commit gate

- Gate-Edit and Test-Removal ids are checked for shape (D-<digits>) only, not against the decision log.
- The first push of a new ref (all-zero before sha) is not gated, a pull request into main still is.
- Merge commits are skipped for the Writer and test rules, their parent commits are checked. A merge that edits a gate file itself (a conflict resolved in `.github/workflows/*`, seen in its combined diff or in the conflict list of its two parents, so keeping one side whole counts too) needs its own `Gate-Edit: D-<digits>` trailer; a clean main-into-lane merge does not. The pre-push hook and the CI step run this, and `merge_batch build` runs the workflow Gate-Edit check on every PR head before it builds.
- The pre-push open-PR check identifies the pushed branch's own PR by the same-repository head branch and the remote tip. For landing trains and batch branches it reads the part table in that PR's body and accepts matching heads that are already in the pushed history. A batch can also use the PR numbers and heads recorded by `merge_batch`, including on its first push. Foreign open PRs still participate in the merge check.
- The Writer may name a Claude model only as `claude-<model> <run|session|uuid id> [(note)]` (shape-only check; `claude-<model>` and the run-hex id are lowercase only, a uuid may be any case; the optional note is one parenthesised span that may not contain `)` (so no nested parens), a newline, or a second `Writer:` marker in any case); the Claude marker list otherwise matches the Writer value by substring and relies on the writer naming itself.
- Copies of gate files under other names are not path-matched (only suffix variants such as .bak are).
- Test removal is detected by name in files whose path looks like a test (tests/ directories, test_* files, *_test.* and *.test.*/*.spec.* files), unconventional locations and deleted conftest.py fixtures are not detected.
- The ci-gate step wiring is checked by tools/gate_wiring_check.py, which the merger runs before merging (it compares the ci-gate job and triggers with the base and demands a Gate-Edit trailer, in the trailer block, on every commit that touches the workflow file; it cannot verify the id).
- Hand-Edit commits are capped at 50 changed lines (interim ceiling, operator 2026-10-25), may not touch the auth/door surface and are listed in the gate log.
- For a Writer-trailer commit the gate checks the trailer text, not that a writer really ran.

`ci_commit_gate.py check --base BASE --head HEAD --item-text PART.txt` warns
for each keeper key named in a UTF-8 part/PR description but absent from writer
commit `Plan-Item` trailers in BASE..HEAD. In GitHub CI the PR title and body
come from `GITHUB_EVENT_PATH`; local callers supply `--item-text`. Coverage is
advisory: missing keys print warnings, while unreadable text or Git failures
fail the check. The policy runs in Rust (`pg-policy --plan-item-trailers BASE HEAD`)
and requires Cargo. Use a trailer per fixed key, including subitems of a parent;
legacy `Closes:` tokens and merge-only trailers do not count. Named references
that the PR does not fix can also warn and should be checked by the reviewer.

## Job display names and redundancy audit

Job ids in `tests.yml` stay fixed (`needs`, `tools/ci_select.py` outputs and `tools/dell_ci_jobs.py` use them). The `name:` of each job is what a pull request lists and what the check-run API reports; `ci-gate` keeps its name because branch protection uses that context. `tests/test_ci_job_names.py` fails when a job has no display name, two jobs share one, or `tools/merge_batch_land.py` (`JOB_DISPLAY`, `SHARD_DISPLAY`) disagrees with the workflow. Shard numbers in the names count from 1.

Audit of what a full run executes (no job was merged or re-wired; that needs a router row). A test is marked duplicate only when it runs twice on the same store, platform and toolchain.

| Job id | Display name | Runs | Same-store/platform duplicate |
| --- | --- | --- | --- |
| `select` | Select suites for this change | `tools/ci_select.py` | none |
| `scrub` | Public scrub: no private names or secrets | scrub tool | none |
| `file-size` | File size limit (1,000 lines) | `tools/check_file_size.py` | none |
| `new-code-lang` | New code is Rust | `tools/check_new_code_lang.py` | none |
| `changelog-docs` | Changelog fragment and docs | `tools/check_changelog_docs.py`, commit gate | none |
| `pytest` | Python tests, SQLite keeper (shard N of M) | `tests` (sharded), minus `tests/browser`, on the SQLite keeper | none: shards are disjoint; `tests/contract` also runs on Postgres, a different store |
| `pytest-postgres` | Python tests, Postgres keeper: contract and storage (shard N of 3) | `tests/contract`, `test_keeper_pg_*`, `test_projector_ddl`, `test_worker_claim`, `test_claim_parity_dispatch`, keeper tests that do not name sqlite3 | none: same files as `pytest` run on a different store on purpose |
| `browser` | UI tests in headless Chromium | `tests/browser` (excluded from `pytest`) | none |
| `rust` | Rust workspace on Linux: fmt, clippy, tests | fmt, clippy, windows-gnu check, workspace `cargo test`, `native_writer` again under Python 3.14 | `pg-spawnd --test native_writer` runs in the workspace test (Python 3.12) and again (Python 3.14): different toolchain, kept |
| `rust-windows` | Rust spawner and worker core tests on Windows | `cargo test -p pg-spawnd`, `-p pg-worker-core` | runs crates also tested by `rust`, on Windows: different platform |
| `rust-worker` | Rust worker crate: fmt, clippy, tests | standalone `rust/worker` crate (not in the workspace) | none |
| `rust-spike` | Rust replay spike tests | `rust/spikes/temporal-spike` replay test | none |
| `ci-gate` | ci-gate | aggregates the jobs above | none |


## Changed-test replay for the Python batch builder

`python3 tools/merge_batch.py build` requires five consistent observations of each applicable changed test in addition
to the part's hosted Tests run and successful `ci-gate`. Use the declared parent head as a stacked part's comparison
base. Use the fetched protected-branch head for an independent part. The receipt records the fork point
(`git merge-base BASE PART_SHA`), so it stays valid when main moves on: a part behind main is neither re-merged nor
replayed again before it enters a train. Generate separate receipts on the hosts and in
the environments selected by the part's changes.

```sh
python3 tools/ci_select.py entry-set --base BASE_SHA --head PART_SHA --replay --environment default
```

The replay uses a detached checkout of `PART_SHA`. It runs changed Python test files and Rust test functions whose
lines changed, following edited renames to their destination. Linux runs `default`, `postgres` (with `PG_DSN`), and
`browser`. The `windows` replay runs on native Windows and uses the Rust packages selected by the Windows CI job.
The builder compares the receipt's base, head, environment, and selected inventory to its own Git calculation.
A test skipped consistently in its environment counts as inapplicable. A missing observation, consistent failure,
or a mix of results refuses readiness. Mixed pass, fail, or skip outcomes are reported as `FLAKY`.

The producer and builder use the same `PLANGRAPH_TELEMETRY_DIR` (default `~/.local/share/plangraph/telemetry`).
For a replay on another host, place its receipt and preserved evidence in the builder's telemetry store.
Below `entry-replay/PART_SHA`, `ENVIRONMENT.json` is the latest receipt. Each replay keeps its own receipt
and separate stdout and stderr files. Their paths in the receipt are relative to the part directory.
An empty applicable inventory
needs no replay. The ordinary `entry-set --run` and hosted CI checks remain required where already selected.

This is the documented Python entry point. Train 68 used manual readiness. Active-train adoption and a live
receipt with the ordinary required CI result are still pending.
