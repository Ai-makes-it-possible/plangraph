# SKILL-EFFICIENCY-REVIEW

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:SKILL-EFFICIENCY-REVIEW`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `36b568c109a6a72e8e93d0da6b2bedf65a39e517464f7b3cedc1a6defe2927ef`
- tree SHA-256. `fe2da6e587841b84f160df4cbb0c49633af529fb5f1cf26eee2447c146ad502d`
- evidence_after_deploy. No deploy needed. Require a worked current-window reading, exact-head authorized first review and green documentation checks before landing.

## Objective

Write a reviewed repository skill for comparing pipeline speed and cost against previous days and weeks.

## Decision sources

D-7031 governs the first review and its authorization. `skills/plangraph-oversight/SKILL.md:133-139` discusses operational delay but does not specify the 12-line efficiency report. `docs/throughput-telemetry.md`, `docs/weekly-five-numbers.md`, and `rust/plangraph-cli/src/throughput/weekly.rs::report` own existing metric meaning. The supplied November trigger establishes questions to investigate. The example’s current figures must be measured and timestamped when the skill is written.

## State and ownership

The skill owns procedure and report format. It reads existing throughput, CI, forge and attempt evidence. Record source timestamps, exact commands, denominators, attribution and gaps. Store the worked example with sanitized aggregate figures. Preserve access boundaries for raw calls and worker records.

## Call paths

Add one skill under `skills/` and index the role/trigger in `AGENTS.md`. Direct the reader to the existing build-to-green and throughput views, forge create/merge records and attempt usage. Give each data source a verified command, fields, elapsed-unit and missing-data rule. Compare like-for-like completed UTC windows over the previous day and seven-day baseline, with partial-day windows clearly labeled. Show item counts, PR creation-to-merge time, stage delays, token and cost split and coverage in at most twelve report lines. Include one worked reading with the same report shape.

## Reuse

Use `skills/skill-writer/SKILL.md` for the skill and eval shape, `docs/evidence/navigation/README.md` for evidence replay conventions, and the existing CLI reports rather than another collector.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `efficiency-review-current-window` | `skills/efficiency-review/evals/evals.json` | new |
| `efficiency-review-near-miss` | `skills/efficiency-review/evals/evals.json` | new |

Write the two named evals with unique IDs, prompts, and 1–3 `must` and `must_not` phrases each, as verified by `tests/test_skill_evals.py:32`. Cover a worked efficiency reading with missing usage, a partial day and mixed PR dispositions, and a near-miss outside the skill trigger. Verify comparable windows, exact commands, a report of at most twelve lines and explicit gaps. Use the skill-writer Done check for lint, the four suites, line and word results, AGENTS trigger, inventory and the separately authorized review. Independently replay the worked reading from its stored input references.

## Non-goals

Keep telemetry collection and efficiency decisions with their current owners. The worked example is a sourced reading.

## Acceptance

Run `git diff --check && python3 tools/skill-rules.py lint skills/efficiency-review && python3 -m pytest -q tests/test_skill_evals.py tests/test_skills_roles.py tests/test_skill_rules.py tests/test_skill_rule_disposition.py && wc -l -w skills/efficiency-review/SKILL.md`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- If the exact D-7031 designated leg is unavailable or the author shares its family, should the run substitute an eligible GPT-family reviewer or hold? Default proposed is to substitute the review leg the current rules name (D-7461, D-7465) and continue; do not wait for the owner.
- Which trusted source publishes the worked current-day token and cost split? Use the existing usage ledger where available or a clearly labeled covered subset. Default proposed is a covered subset with explicit missing costs.
