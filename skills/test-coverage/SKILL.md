---
name: test-coverage
description: Select affected tests and improve coverage with comparable evidence. Use when a change needs a bounded test run, a selector or guard needs verification, or line, branch, timing, or mutation results guide test improvements.
---

# Test selection and coverage

## Choose the smallest informative run

1. When a brief, check, CI job, or review names failures, run only the named failing tests
   first. Record the exact invocation and failure cause. Fix and rerun that selection
   until green, then run the affected suite once.
2. For any change, select changed tests and tests that can reach the changed behavior.
   Include indirect consumers through shared fixtures, registered plugins, generated
   code, or dynamic dispatch. Add guards that scan source or configuration even when
   they import none of the changed code. Inspect the selection before executing it.
3. Give the selector a fresh-checkout fallback based on explicit targets or static
   dependencies. Verify that it finds affected tests without a warm cache. Explain
   which shared configuration edge widens the selection. For a scanning guard, test a
   valid case and a planted violation that reaches the guard and fails as expected.
4. Widen to the authorized suite for changes to shared roots whose impact cannot be
   bounded, cross-test interference that needs a wider reproducer, or a scheduled
   baseline or release check. Before launching, check disk and memory headroom for
   builds, coverage profiles, and logs. Use approved output paths outside the checkout,
   honor worker limits, and clean up only artifacts from your run.

**Rust.** Preview the nextest filterset with `cargo nextest list -p my_crate -E
'test(=tests::reject_empty)'` and reuse the package, filter, features, and profile in
`cargo nextest run`. Filtersets match known test metadata. Use the dependency graph
and known callers to decide what belongs in the filter. Include doctests separately
with `cargo test -p my_crate --doc` when the change reaches them.

**Python.** Preview with `pytest --collect-only` and explicit file paths or node IDs.
Reuse the targets and collection settings for the run. Use `-k` for name expressions
and `-m` for markers. With no explicit targets pytest uses configured collection.
pytest-testmon can narrow the run using previously observed Python execution. Update
its dependency data with a successful baseline and add explicit targets for dependencies
it cannot observe, such as external services and data files.

## Improve coverage in short iterations

1. From the latest relevant report, pick a module below the project target. Inspect
   missed lines and branches. Prioritize changed behavior, validation, and errors. Use
   controlled inputs at the production entry point and assert the result, error, or
   invariant that matters to callers.
2. Measure a small test selection in the relevant source scope and retain missing-line
   or machine-readable output. Add a case for the uncovered condition and rerun the
   same selection with the same measurement settings. Expand to affected consumers
   and guards before publishing a fresh result. Repair test failures before treating
   a measurement as current evidence.
3. Isolate measurement data per campaign. Combine shards only from the same source revision,
   compatible builds and measurement settings, and the same planned campaign. When
   refreshing an incremental report at a later revision, replace the whole measured module row.
   Preserve the archived baseline and label carried rows with their source revision and
   scope. Changes to tests or fixtures can invalidate measurements for unedited modules.
   Refresh those rows explicitly.
4. Record the revision, exact invocation, selected targets, scope, toolchain, coverage
   mode, test outcomes, and measured result. A focused result applies to its recorded
   scope. A release gate needs a coherent run at one revision with the project's
   established settings and scope. When asked only to summarize a completed report,
   use the published report's revision and scope.

**Rust.** Use cargo-llvm-cov with the matching LLVM tools for source-based coverage.
Use `cargo llvm-cov nextest` with the same package and filterset as the focused run,
and `--show-missing-lines` or JSON output to inspect misses. Record line, region, or
branch counts as reported, including feature flags and doctest inclusion. For
per-test evidence, run one exact test per isolated measurement and retain a report
keyed by test ID. For aggregates, merge compatible profiles using the coverage tool.

**Python.** Use coverage.py with the intended source scope and branch setting.
Use measurement contexts from the runner or pytest-cov's `--cov-context=test` when
you need test attribution and the plugin is configured. Preserve context in
`coverage json --show-contexts`. For shard runs, write separate data files with
parallel mode, normalize source paths when necessary, and use `coverage combine`
before reporting. Keep fixture or collection execution attributable only where the
recorded context supports it.

## Investigate slow tests and weak assertions

- Separate build or collection from test execution. Use nextest's `SLOW` status
  and final durations with the configured `slow-timeout`, or pytest's `--durations`
  for setup, call, and teardown. Mark unavailable phases. Compare wall time with
  worker totals and compare coverage and ordinary timings in separate runs with
  comparable selections and settings. Investigate slow cases before tuning workers.
- Use per-test execution data to find candidate overlap. Check fixtures, input classes,
  assertions, branches, and isolation before consolidating tests. Preserve each
  distinct behavioral check.
- When coverage looks sufficient but an important assertion may be weak, establish a
  passing baseline and mutate a small scope. Use `cargo mutants --file 'src/parser.rs'`
  in Rust or `mutmut run 'my_module.my_function*'` in Python. Inspect a viable
  survivor for a meaningful behavior change, strengthen the assertion, and rerun
  that mutant. Record build failures and timeouts separately from assertion outcomes.

## Project fit

Read the project's selector command, required guard set, authorized suite command,
coverage target and measurement scope, and protected paths before running checks.
Use its resource budgets, artifact locations, and cleanup rules.

<!-- end general skill -->

### Plangraph

Use [the test guide](../../docs/TESTING.md) for affected selection and CI, the
[batch writer checks](../batch-writer/SKILL.md) for the required writer guards,
and [Rust build rules](../rust-builds/SKILL.md) for local build limits and targets.
