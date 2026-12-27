---
name: coding-principles
description: Apply test-first development, single ownership of logic, and production-path verification. Use when implementing, refactoring, fixing bugs, or preparing a job over a full dataset.
---

# Coding Principles

Follow rigid principles as written. Apply the project's more specific workflow where one exists.

## Principle 1 — DRY / Single Source of Truth

Every fact, rule, or piece of logic has exactly one authoritative home. Other
places reference it; they do not restate it.

- Extract a shared unit on the **second real duplication**, not the first and not the third.
  Config, constants, and copy live in one place and are imported. Link to the skill from project instructions so its rules have one home.

## Principle 2 — Test-Driven Development (rigid)

Write the failing test first, watch it fail, write the minimal code to pass, then refactor.

- Red → Green → Refactor, one behavior at a time; a bug fix starts with a test that reproduces it.
  Never write implementation before a test demands it.

Use [test-coverage](../test-coverage/SKILL.md) when choosing which tests to run or
using coverage evidence to find the next behavior to exercise.

## Principle 3 — Single Responsibility

Each module, file, function, and skill does one thing and has one reason to change.
If you can't describe a unit without "and", split it.

- Apply the project's file-size budget and split by responsibility when it is exceeded.

## Principle 4 — Document the *why*

Comments and docs state the constraint, the tradeoff, the non-obvious reason; code shows what and how.

- Keep `SKILL.md` / `README` in sync with behavior in the same change, never as a follow-up.
  Public interfaces get a one-line contract: what it does, how to call it, what it needs.
- Update interface documentation and usage examples in the same change.

## Principle 5 — Backtracking via changelogs and ADRs (rigid)

Any future agent must be able to reconstruct *why* a change was made and revert
it safely.

- Maintain a `CHANGELOG.md` (Keep a Changelog style), one entry per meaningful change, newest first.
- Record non-obvious decisions as ADRs in the project's decision log.
- Commits are small, each independently revertible, with a message that states intent.

## Principle 6 — Navigate by symbol; verify at the real thing

Use semantic tools before brute-force file reads; verify through the tool that observes the real thing.

- Use a symbol index or language server to locate definitions and callers. Use text
  search for prose and configuration. Go to the authoritative source for rules.
- When a change affects browser output, verify it in a browser.
- If a tool is genuinely down, fall back **and say which one**.

## Principle 7 — Scratch script and filesystem hygiene

Put throwaway scripts and queries in the project's designated scratch area. Delete
them when the work is done.

## Principle 8 — Change the coupled state in the same act (rigid)

Before changing anything, name what **derives from** it and what **points at** it, and
update those in the same change.

**Fix the condition, not the instances.** Select by the property that makes them wrong,
not by the symptom that has surfaced so far.

## Principle 9 — Verify through the path production takes (rigid)

A check that exercises the fallback proves nothing about the real system. Before
believing a verification, ask: **which branch does production take, and did I take
it?** Prefer asserting on the caller's real entry point over a convenient inner function.

Capture unfiltered logs and the exit status for long or remote checks. Summarize the
recorded results and retain the evidence for failures until they are fixed.

## Principle 10 — Develop on small batches; run the full data once (rigid)

Iterate on the **smallest input that can show the effect** and process the full
dataset **once**, when the method has stopped changing. Climb the data ladder; never
skip a rung: (1) small artificial data with a known output, (2) a small real slice
chosen to cover the variation, (3) the full data. A red result at any rung sends you
back to rung 1. Read stored figures instead of recomputing them at scale, label every
number with its sample, share the machine.

## Principle 11 — Telemetry: every path leaves a record that explains it (rigid)

Every command, job, unit and gate you add writes what an investigator needs to see
what happened, when, for which item and why, and something reads it: one structured
record per run, a wait that records since when and why, stored state instead of
per-read rebuilds, a refusal that names what it looked for, and a done criterion
that says how the failure shows up.

## Project fit

Set the toolchain and check commands, code and doc ownership, file-size budget,
documentation and changelog requirements, scratch locations, and telemetry conventions.

<!-- end general skill -->

### Plangraph

- Use the [batch writer](../batch-writer/SKILL.md) for grouped implementation and gates. Keep hand-written source, test, script, playbook and doc files at most 400 lines.
  Split by responsibility before adding more to a larger file.
- Every new or changed function gets a doc comment (Rust `///`, Python docstring).
  Every new command, subcommand or behaviour gets its docs page section and a
  declaration in `capabilities.d/<ITEM>.toml` with that page. Map new source files in `docs-map.d/`
  for `tools/check_changelog_docs.py` so later changes update docs. Missing docs are a MED finding.
- Use LSP or `pg-ctx nav <symbol|path|key>` in Codex and agy. Use Serena or
  Graphify when provided. See the `mcp-servers-setup` skill when tooling fails.
  Find rules via AGENTS.md and use [structured memory](../structured-memory/SKILL.md)
  and Omnigraph for recall.
- Keep `CLAUDE.md` a pointer to the rules. Use `docs/decisions/NNNN-title.md` for ADRs,
  `.claude/scratch/` or `scratch/` for scratch files, and Playwright for browser checks.
  Apply `superpowers:systematic-debugging` and `superpowers:test-driven-development`
  when those skills govern the work.
- Read [red flags](references/red-flags.md) when considering a shortcut on Principles 1-9.
  Read [changelog backtracking](references/changelog-backtracking.md) for change records,
  [small batches](references/small-batches.md) before a full data job,
  [telemetry](references/telemetry.md) when adding a command, job, unit, gate, queue,
  or alert, and the [checklist](references/checklist.md) before reporting.

**Capture first, filter the file.** A command that runs over 60 s, on another host or over the
network (test suite, CI shard, build, `gh run view --log`, an ssh run) writes all its output and
its exit code to a named log file: `cmd > "$log" 2>&1; echo "rc=$?" >> "$log"`, or
`set -o pipefail; cmd 2>&1 | tee "$log"; echo "rc=${PIPESTATUS[0]}" >> "$log"`. Never put `grep`, `tail` or `head` on the producing
side: a filter that matches nothing loses the run. Scan the file by script (exit code, counts,
`FAILED` ids, the summary line; the last 40 lines when the summary is missing, which means the run
was killed), keep only that summary in context, and never rerun a command to see its output
another way. Delete the log once its facts are recorded; keep a failed run's log until the fix
lands. Use the repository's timeout and report settings (`PYTEST_TEST_TIMEOUT`,
`docs/TESTING.md`): a per-test timeout names a hung test even if the run is killed, while
`-rfE` and `--durations` print only in a finished run's summary.

## Learn as you go

- When something fails, stalls or surprises you (a wrong assumption, a tool that lied, a gate
  that blocked valid work, a check that passed wrong work), report one line to your
  orchestrator in the same turn: `LESSON <what happened> <evidence: run id, file:line, command output>`.
- The orchestrator defines an `LE-*` keeper item the same beat: what happened with evidence,
  the cause, the change in code that prevents it, a done check. A prompt line or a memory note
  is never the fix.
- Before you start work in an area, read the open and done `LE-*` items that name its files.
- A lesson that happens twice raises the priority of its item.
