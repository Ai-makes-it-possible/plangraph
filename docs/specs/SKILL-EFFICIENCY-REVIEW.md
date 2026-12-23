# SKILL-EFFICIENCY-REVIEW

- plan_source. Supplied sb7 order of 2026-12-21, keeper item plangraph:SKILL-EFFICIENCY-REVIEW; the item text is not re-fetched here, its done text is quoted in Acceptance. Source digest SHA-256 e49fdd45e2aec1cd87737d9460e277e801f82477b2dc97c8b010f3cd9707c990 (of the earlier plan_source line)
- base commit. cb53b6010bdb3307df0fbb5c6a7e8a4e4812aa71
- card SHA-256. 827154f840dd7d0040eee27d65cb01d2ef77bdff5c8bb8fbd372ee6d1516b429
- tree SHA-256. 2be6a271d043d563ff3cbde1fceec8c1eb725c24fd361287eee2d0ec0f9e9bc8
- evidence_after_deploy. No deploy needed. Require a worked current-window reading, exact-head authorized first review and green documentation checks before landing.

## Dispatch prerequisites

- Held at dispatch false


## Objective

Write a reviewed repository skill for comparing pipeline speed and cost against previous days and weeks.

## Decision sources

No predecessor item. The skill reads the existing throughput views and edits only `AGENTS.md` (one index line) in shared scope; no other spec in this group edits it.

D-7031 governs the first review and its authorization. `skills/plangraph-oversight/SKILL.md:133-139` discusses operational delay but does not specify the 12-line efficiency report. `docs/throughput-telemetry.md`, `docs/weekly-five-numbers.md`, and `rust/plangraph-cli/src/throughput/weekly.rs::report` own existing metric meaning. The supplied November trigger establishes questions to investigate. The example’s current figures must be measured and timestamped when the skill is written.

## State and ownership

The skill owns procedure and report format. It reads existing throughput, CI, forge and attempt evidence. Record source timestamps, exact commands, denominators, attribution and gaps. Store the worked example with sanitized aggregate figures. Preserve access boundaries for raw calls and worker records.

## Call paths

- E1. An agent that reads `skills/efficiency-review/SKILL.md` and follows it. Add the skill under `skills/`. Direct the reader to the existing build-to-green and throughput views, forge create/merge records and attempt usage. Give each data source a verified command, fields, elapsed unit and missing-data rule. Compare like-for-like completed UTC windows over the previous day and the seven-day baseline, with partial-day windows labeled. Show item counts, PR creation-to-merge time, stage delays, token and cost split and coverage in at most twelve report lines. Include one worked reading with the same report shape.
- E2. The role index in `AGENTS.md`, which names the trigger and the skill path (one line, as the other skills are indexed). The existing Rust documentation check `rust/plangraph-cli/tests/handoff_form_skill.rs::agents_names_every_skill_directory_and_the_integration_branches` already fails when `AGENTS.md` lacks `skills/<name>/` for any skill directory; it runs unchanged. Add one test beside it in the same file (no new Python, no new file).

## Reuse

Use `skills/skill-writer/SKILL.md` for the skill and eval shape, `docs/evidence/navigation/README.md` for evidence replay conventions, and the existing CLI reports rather than another collector.

## Tests

- X1. E1, changed. pytest tests/test_skill_evals.py::test_evals_shape_and_unique_ids. Asserts B1's eval shape. Both named evals (`efficiency-review-current-window`, `efficiency-review-near-miss`) exist in `skills/efficiency-review/evals/evals.json` with unique IDs, a prompt and 1-3 `must` and `must_not` phrases each.
- X2. E1, changed. pytest tests/test_skill_evals.py::test_must_phrases_appear_in_skill_text. Asserts B1's phrase coverage. Each `must` phrase appears in the skill text.
- X3. E2, changed. cargo target handoff_form_skill::agents_indexes_efficiency_review_trigger_and_path. Asserts B2's index result. Reads `AGENTS.md`, finds the one line that names `skills/efficiency-review/SKILL.md`, and requires non-empty trigger text after the colon on that line (the moment to read it). It fails on the base, where the line is missing. The existing check named under E2 must stay green. The Python front-matter and size test `tests/test_skills_roles.py::test_skill_front_matter_and_size` still runs as an existing check, unchanged.

A phrase check is not a behaviour check (`skills/skill-writer/SKILL.md:85`). The behaviour is judged on fresh agents: run each of the two eval prompts once without the skill (or with the old text) and once with it, and quote the result per eval in the pull request. The `current-window` pass condition: the with-skill answer is at most twelve lines, names both windows as completed UTC windows, gives the exact command per source and lists missing usage as a gap; the without-skill run must fail at least one of these, else replace the phrase. The `near-miss` pass condition: the with-skill run does not start an efficiency reading and says which skill or owner applies. Use the skill-writer Done check for lint, the four suites, line and word counts, the AGENTS trigger and inventory, and the separately authorized review. Replay the worked reading from its stored input references.

## Non-goals

Keep telemetry collection and efficiency decisions with their current owners. The worked example is a sourced reading.

## Acceptance

Item outcome (card, unchanged): "Write a reviewed repository skill for comparing pipeline speed and cost against previous days and weeks." Done also needs a worked current-window reading, an exact-head authorized first review and green documentation checks (evidence_after_deploy).

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The skill and its two evals exist and pass the skill suites; on fresh agents the with-skill run meets the pass condition of each eval and the without-skill run does not. | X1 X2<br>judged E1: phrase checks never run the prompts / the fresh-agent runs with and without the skill are quoted per eval and the twelve-line report and the near-miss meet their stated pass conditions / the pull request text with both runs per eval |
| B2 | E2 | `AGENTS.md` indexes the skill trigger and the documentation checks are green. | X3 |

Run `git diff --check && python3 tools/skill-rules.py lint skills/efficiency-review && python3 -m pytest -q tests/test_skill_evals.py tests/test_skills_roles.py tests/test_skill_rules.py tests/test_skill_rule_disposition.py && cargo test -p plangraph-cli --test handoff_form_skill && wc -l -w skills/efficiency-review/SKILL.md`. Verify that all named fixtures are selected and that the recorded worked reading matches its pinned inputs.

## Open questions

- If the exact D-7031 designated leg is unavailable or the author shares its family, should the run substitute an eligible GPT-family reviewer or hold? Decided default: substitute the review leg the current rules name (D-7461, D-7465: GPT 6.2 reviews the Claude-written skill) and continue; nothing waits for the owner.
- Which trusted source publishes the worked current-day token and cost split? Use the existing usage ledger where available or a clearly labeled covered subset. Decided default: a covered subset with explicit missing costs.
