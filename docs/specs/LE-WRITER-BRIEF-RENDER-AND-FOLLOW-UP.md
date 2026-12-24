# LE-WRITER-BRIEF-RENDER-AND-FOLLOW-UP

- plan_source. keeper item plangraph:LE-WRITER-BRIEF-RENDER-AND-FOLLOW-UP (rest of the brief audit of 2026-11-24). Source digest SHA-256 c20067172790c3c7550e732d9e1d50b861d0e5857a5991c74091fafdfc5939e1 (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 758d3eb9ac7be9207b59d3dde81c2c71db1b557f167509bd4d13a4caaceaf6b6
- tree SHA-256. 3d0e939a6313fcbda2469f1947b323cb1f25309a6df14770367aa4365a7dacce
- evidence_after_deploy. One day after the hosts have the change, run the one command in Acceptance and record the word counts beside the baseline of 2026-11-24 (22 briefs, median 2704 words).

## Dispatch prerequisites

- Held at dispatch false

## Objective

A batch writer brief whose run values order what a skill rule forbids is refused, and the skill says which text wins.

## Decision sources

- Built already, keep it: items render before the run block and the run block holds at most 150 words (`rust/pg-spawnd/src/batch_writer_brief.rs::render_input`, `render_run`, `RUN_WORD_LIMIT`; test `batch_writer_brief_tests.rs::run_values_count_prose_and_refuse_over_budget`); empty headings and cut text are refused (`item_content_problem`; test `a_cut_or_empty_item_section_refuses_the_item_by_key`).
- Decided: the fix-round half (findings grouped by file, one class line per finding) is not part of this item.
- Decided: the incidents of 2026-12-13 about the driver's trailer gate, the repeated follow-up and the two Python freeze gates are not in the item's done line and are not part of this specification. Only the named-head merge incident is.
- Decided: item text is never checked for contradictions, because a decision in the specification governs the run.

## State and ownership

New in `batch_writer_brief.rs`: a table `RUN_CONTRADICTIONS: [(&str, &str)]` of (rule id, lower-case phrase), and one function `check_contradictions(run, lane_override)` over the run values `name`, `writer_family`, `status_file`, `review_cmd`, every trailer and the lane override:

| Rule id | Phrase |
| --- | --- |
| no-reset | `git reset` |
| no-push | `git push` |
| no-merge | `git merge` |
| no-bypass | `--no-verify` |
| no-full-suite | `full test suite` |

A hit refuses with `batch writer Run values contradict the skill rule <id>`. Both `render_input` and `typed_keys` call the function: `typed_keys` is the admission path (`lane_guard::launch_keys`, `head_gate.rs`) and never reaches `render_run`.

`skills/batch-writer/SKILL.md`, under the Run values paragraph, gets: "A decision written in an item specification or a fix-round file governs the run where it differs from this skill. Merging or cherry-picking a head that such a text names by its full SHA is such a decision. Merging main into your branch is not."

## Call paths

- E1. `native_writer_commands.rs` and the fleet launcher -> `batch_writer_brief::render_in` / `render_input` -> `check_contradictions`. Admission: `lane_guard::launch_keys` -> `typed_keys` -> `check_contradictions`.

## Reuse

`render_run`'s value list and `single_line` check; the fixture `rust/pg-spawnd/tests/fixtures/batch-writer-input.txt`.

## Tests

- X1. E1, changed. cargo target pg-spawnd::batch_writer_brief::tests::run_values_that_order_a_forbidden_step_are_refused. Asserts B1's refusal: each phrase of the table placed in `review_cmd` or a trailer refuses with its rule id, and `lane_guard::launch_keys`, the admission boundary, returns the same error. Fails on the base.
- X2. E1, changed. cargo target pg-spawnd::batch_writer_brief::tests::the_skill_lets_the_item_text_decide. Asserts B2's precedence: the batch-writer skill text holds the three sentences, and an item brief that orders `git merge` of a named head still renders. Fails on the base.
- X3. E1, preserved. cargo target pg-spawnd::batch_writer_brief::tests::a_feeder_batch_renders_as_a_batch_for_the_batch_writer_skill. Asserts B3's unchanged brief.

## Non-goals

No change of the fix-round prompt, of the driver gates or of the word budget.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A run value that orders a forbidden step is refused with the rule id. | X1 |
| B2 | E1 | The skill states that the item text decides, named-head merge included. | X2 |
| B3 | E1 | A feeder batch renders as before. | X3 |

`docs/operations/spawner-admission-contracts.md` and `docs/SPAWNER.md` each get the refusal in one sentence (the docs-map asks for both).

Live, on a writer host, with `<state>` the spawner state directory: `find <state> -name prompt.txt -mtime -1 -exec grep -l "Batch writer brief" {} + | xargs wc -w | sort -n`

The card's `check_cmd` passes.
