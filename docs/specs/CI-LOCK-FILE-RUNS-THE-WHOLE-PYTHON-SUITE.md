# CI-LOCK-FILE-RUNS-THE-WHOLE-PYTHON-SUITE

- plan_source. `plangraph:CI-LOCK-FILE-RUNS-THE-WHOLE-PYTHON-SUITE`, after pull request 1650 of 2026-12-23. SHA-256 72ef96f891288a0301fd9e9bf31f873efbf17a028c86d048b036fb45c780d51e (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 48040f72511716440992b746489db923baec57f349faedca8889d440de6e7c5a
- tree SHA-256. aad5bffa6206a804a7fa39c66b8e161190298369248ccf5359c79beabdc8f8b1
- evidence_after_deploy. The next pull request that changes `requirements-ci.txt` shows every general and Postgres Python shard running `tests` as a whole.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A pull request that changes a file that fixes the versions of the Python test environment runs every Python shard with all tests. When the pinned version of playwright changes, the browser suite runs too. Today `requirements-ci.txt` alone selects the `pytest` job, which then picks tests by changed source files and finds none.

## Decision sources

- Decided: the files are `requirements-ci.txt` and `pyproject.toml`.
- Decided: `ci select` writes a new output `pytest-whole=true` for an affected `pull_request` run with such a file, and sets `pytest` and `pytest-postgres` to true. It does **not** set `full`: a `full` pull request is recorded as fully tested, but its Rust suites are only the affected ones.
- Decided: playwright changed means the lines of `requirements-ci.txt` that start with `playwright==` or `pytest-playwright==` differ between base and head; then `browser=true`. When base or head cannot be read, `browser=true`.
- Decided: in `tests.yml` every place that chooses between the affected plan and `tests` in the two Python jobs treats `pytest-whole` like `full`, and their extra shards are added for it too. The select job exports the output. The shared helper build stays tied to `full`; a shard builds its own.
- Decided: a merge group is unchanged.
- The shard count needs no change: the step that runs pytest in each of the two jobs sets `PYTEST_SHARD` from `strategy.job-total`, which overrides the job value, so an added shard counts itself.

## State and ownership

- `ci_select` alone decides; the workflow only reads the output.

## Call paths

- E1. `plangraph ci select --event pull_request` → `command::selection_report` → `selection::environment_lock` (new) → `write_selection`.
- E2. `.github/workflows/tests.yml`: outputs of `select`, jobs `pytest` and `pytest-postgres`.

## Reuse

- `selection::is_ci_dependency` keeps its meaning. `selection::budget` is unchanged.
- `range_paths` and the Git read of `command.rs`.

## Non-goals

- A change of `tools/affected_tests.py` or any Python file.
- The duration budget of the merge group (item CI-MERGE-GROUP-WITHIN-25-MIN).

## Tests

X1, X3 and X4 fail today, because no output `pytest-whole` exists. X2 is a preservation check that holds today.

- X1. E1, changed. cargo target plangraph-cli::ci_select_entry::a_lock_file_change_selects_the_whole_python_suite. Asserts B1's outputs for a diff of only `requirements-ci.txt` and for one of only `pyproject.toml`, with `full` absent or false.
- X2. E1, changed. cargo target plangraph-cli::ci_select_entry::a_python_source_change_keeps_the_affected_selection. Asserts B2's missing `pytest-whole`.
- X3. E1, changed. cargo target plangraph-cli::ci_select_entry::only_a_playwright_change_selects_the_browser_suite. Asserts B3's two diffs.
- X4. E2, changed. cargo target plangraph-cli::ci_workflow_rules::pytest_selection::every_affected_plan_guard_also_reads_pytest_whole. Asserts B4's guards, shard lists, exported output and that both pytest run steps keep `matrix.shard` as the shard index and `strategy.job-total` as the count.

## Acceptance

Command: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test ci_select_entry --test ci_workflow_rules`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A lock file change selects both Python suites as a whole. | X1 |
| B2 | E1 | A Python source change keeps the affected selection. | X2 |
| B3 | E1 | The browser suite follows a playwright change. | X3 |
| B4 | E2 | The workflow runs all shards with all tests when the output is set. | X4 |
| B5 | E2 | The next library update shows the whole suite on its pull request. | judged: needs a real pull request / every Python shard ran the plan with `tests` / the step "Check nonempty selection" in the job log |
