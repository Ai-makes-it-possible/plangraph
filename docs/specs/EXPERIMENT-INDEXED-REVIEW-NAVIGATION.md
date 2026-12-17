# EXPERIMENT-INDEXED-REVIEW-NAVIGATION

plan_source: PLAN-pipeline-2026-12-17.v1.1.md S4 (SHA-256 84acacde171b9014d9b0e5a8fccbb38afa99f5080e88057b1c85e2979b37b79c)
base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 2197974636acba3b8f1ade28895983f3ab901a27966377e3a03d5c7cfdff1f48
tree SHA-256: a217c98fb94ef5b784087ebe72b2d4716f3807d987bd3dac13f3f5f99922b8b9
evidence_after_deploy: Attach masked paired counts, eligibility and trace completeness, confirmed findings and audit misses, navigational outcomes, and the delivered inline evidence digest report.

## Objective

Measure the effect of indexed navigation on equivalent review tasks and verify the source delivered to inline-only seats.

## Decision sources

- Start from the recorded main commit. MAP2 §1 proposes this new key and §3 assigns navigation availability to U4 (`LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS`) and index maintenance to the existing index owner. The replay implementation uses main interfaces. A live harness arm enters only after U4 or a read-only in-seat probe demonstrates the exact existing `pg-ctx nav` invocation can run on that transport. Apply plan §3.5 S4, §§4 and 7, D-i and D-j, plus review r1–r3 B14/B15. No experimental output enters counted review, retries, or train actions.
- Use the existing benchmark protocol in `docs/evidence/navigation/README.md` and seeded tasks from `tasks.md`, with held-back rubrics from `references.md`. Freeze task, repository commit and tree, patch digest, scoped expected lookup targets, known defects, fixture producer, harness/leg, effort, context and time limits before assignment. Use synthetic changes or sealed historical snapshots in read-only tasks. Match both arms within task, harness, model, effort and source size. Randomize which arm starts with a recorded seed and use fresh isolated seats. Indexed seats get the existing exact-commit index and can still use targeted text tools. Unindexed seats get the same fixture and ordinary read/search tools without index access. Reject contamination if an unindexed seat reads generated index output or an indexed result has a mismatching commit or index identity. A timeout is a task outcome. Incomplete tool traces are unavailable for call-level outcomes. Preserve both.
- An indexed lookup succeeds only when a read-only in-seat nav result has the pinned index and correct path/qualified symbol or caller and the cited location matches source. The control succeeds if it independently supplies the same correct location from its allowed tools. Launcher-side precomputation is logged separately. Treat missing exit/result or parsed request-only events as unverified. R8 §6's one observed nav command and 23/30 structured review traces prove neither successful resolution nor universal availability. Confirm against `native_writer_nav.rs::admit`, `review_part_integration.rs::indexed` and the pin and staleness fields in `nav/mod.rs::navigate`.
- Check inline-only seats as a separate delivery control. The coordinator exports the actual launcher-sent bytes/digest plus an expected committed source or hunk inventory with relative paths and range binding. Match every rubric-relevant hunk or source excerpt after the existing escaping, enforce scope and require no tool-only reliance. A filename/size summary, stale range, omitted span or mere declared availability cannot pass. This comparison checks the delivered boundary. `prompt.rs::prepare_review_with_group` and `prompt_input.py::compose` explain why inline-only behavior cannot be inferred from tool traces.
- Trial lasts four calendar weeks from frozen enrollment with at least 30 complete paired review tasks and at least 10 independently audited pairs per eligible harness. Apply the decision per harness. Benefit requires at least 90 percent correct indexed lookups, no decline in lookup success versus control, and at least 20 percent fewer unbounded reads per review than a nonzero control. Harm bounds are zero decline in confirmed findings per review, zero increase in audit-missed defects per audited pair and duplicate introductions per 100 scored tasks, and zero missed HIGH attributable to the indexed arm. Trace coverage must be at least 90 percent in each arm and every enrolled inline delivery control must pass. These are prospective margins. Count whole-file visible unbounded reads or equivalent unbounded shell reads once per request with a complete trace. Blinded adjudication compares findings against the known and independently confirmed defects and scores duplicate introductions on the equivalent task diffs. Empty control readings or inadequate cohort/trace evidence are inconclusive. Drop on harm or on measured failure to meet benefit. Adopt only for eligible harnesses meeting every bound.

## State and ownership

The coordinator owns assignment and bundle export. Input is versioned `manifest.json` with UTC bounds, assignment seed, pins, cohort, source artifact digests and relative links to `seats.jsonl`, `events.jsonl`, `inline.jsonl` and `scores.jsonl`. Seat exporters project structured harness tool request and result IDs, start/end and exit/status, operation kind and sanitized evidence. The wire-capture exporter provides delivered range/hunk digests. The blinded scorer supplies per-task target and finding decisions and audit denominator. Deduplicate by seat, attempt and call ID. Treat retries outside the frozen assignment as separately labeled and use the preassigned attempt in the comparison. Verify file and row identities, reject traversal or missing data, and keep raw private evidence only in the argument bundle. A read-only replay refuses before publishing a decision on malformed inputs and always leaves production state untouched.

## Call paths

- E01. Use the existing, authorized read-only review harness or offline replay of its trace, and the installed `pg-ctx nav --commit REV --index IDENTITY` inside the indexed seat. Reuse scoped delivery for inline controls. This spec changes no launch/admission entry. A route without supported tracing is reported unavailable without fallback into the tool cohort.
- E02. `plangraph evidence navigation --bundle DIR` loads and verifies the local bundle and prints machine-readable paired outcomes. Failed or unavailable captures stay in the coverage totals. Loading the same frozen bundle yields the same figures after restart.

## Reuse

Reuse `rust/pg-ctx/src/nav/mod.rs::build` and `navigate`, `docs/evidence/navigation/README.md` scoring protocol, `rust/plangraph-cli/src/review_pack.rs::run` for precomputed context when configured, and the normal evidence command in `rust/plangraph-cli/src/evidence.rs::run`. Compare actual inline output from `rust/pg-spawnd/src/prompt.rs::prepare_review_with_group` and `src/plangraph/spawner/prompt_input.py::compose`. Use existing structured event shapes, including Codex command completion in `rust/pg-spawnd/src/native_writer_session.rs`, and the separately verified R8 run evidence to define the sanitized replay rows. Add no new index or launch path.

## Tests

- X01. E01, changed. cargo target navigation_experiment::indexed_fixture_resolves_a_read_only_pinned_lookup. Asserts B01's real CLI probe, matching snippet, stale-index rejection, and separation of launcher-side results.
- X02. E01, changed. cargo target navigation_experiment::inline_evidence_checks_the_delivered_source. Asserts B01's positive required excerpt and bad scope, summary-only, and missing-span controls using the delivered prompt boundary.
- X03. E02, changed. cargo target navigation_experiment::matched_metrics_drop_on_quality_harm_and_mark_missing_trace. Asserts B02's paired counts, blind audit and duplicate thresholds, trace absence, nonzero baseline and adopted, dropped and inconclusive fixtures.

## Non-goals

This trial does not enable tools in a policy-restricted seat, ship an index, change review credit, or require a new review on accepted code.

## Acceptance

| ID | Entry | Result | Check |
| --- | --- | --- | --- |
| B01 | E01 | Correct source provenance is demonstrated on indexed and inline-only entry paths. | X01 X02 |
| B02 | E02 | Matched review evidence yields a reproducible decision with quality, duplication and missing evidence visible. | X03 |

Run the card command for the new assertions against the replay and installed tool path. A live result is follow-on evidence under the four-week protocol, not a file-level spec check.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test navigation_experiment
```

Ship with: none (measurement starts on verified seats and has an independent evidence path).
