# LE-FIX-ROUND-CLOSES-ONE-INSTANCE-SEAT-FINDS-THE-SIBLING

- plan_source. keeper item plangraph:LE-FIX-ROUND-CLOSES-ONE-INSTANCE-SEAT-FINDS-THE-SIBLING (review-round classification of 2026-11-24). Source digest SHA-256 6647ff826fe993d945c8a2d9897894c420159a86743bbb031956cd2e6847346e (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 0cc1672b3916f29aff4f9a9dcb99b2c790ae06d58c94057be3870618f19383ff
- tree SHA-256. 122f004a2107f4bb0eb7e64b4ac7881c55b8589e74db9af10b6930a87528b863
- evidence_after_deploy. For the first lane stopped with `sibling_churn`, quote the JSON report of `plangraph replan <replan_card of the run record>` (its slices and edges). The rounds to ACCEPT of a slice are the length of `round_reviews` in its run record; put them beside the item's numbers of 2026-11-24.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A fix round answers every HIGH and MED finding with its class and the places searched. A lane with a HIGH in the same file round after round stops, and one command turns its replan into slice items and writers.

## Decision sources

- The item: in 14 of 15 two-round lanes the newer findings sat in the same file or function; lanes ran 5 to 8 rounds and replans were started by hand.
- At the base both fix paths send the review text and check nothing per finding: `native_writer_flow.rs` (`resume_review_fix`) and `native_batch_steps_actions.rs::fix`. The stop rule in `round_progress.rs` counts findings and does not look at files. `round_replan_ports.rs::plan` returns a fixed file grouping, so no planner runs. `plangraph slices define` creates slices without edges.
- Decided: the gate is in the two driver fix paths. The `Class-Search:` commit trailer of `pg-policy` stays as it is.
- Decided: the line format lives in the fix-round prompt, not in the batch-writer skill, so every writer gets it and the skill's word limit is not touched.
- Decided: the count rule (`MAX_ROUNDS`, `STALL_ROUNDS`) and the queued replan jobs stay. `FIX-ROUNDS-ESCALATE-AFTER-THREE` owns them and the ledger of separately started rounds. It writes two of the same files; the later head rebases.
- Decided: `slices define` keeps refusing `depends_on`. The replan verb creates its items itself.
- This also carries the fix-round half of `LE-WRITER-BRIEF-RENDER-AND-FOLLOW-UP`: findings grouped by file.

## State and ownership

New module `rust/pg-spawnd/src/fix_round.rs`, pure functions:

- Findings: the HIGH, MED, P1 and P2 lines of a review text, found with `pre_review::finding_description`, numbered `F1`, `F2`, in order. The file is the first `path:line` token after the severity whose path passes `review_split::valid_diff_path`. A finding without one has no file.
- Prompt: the findings listed under their files (those without a file last), then the instruction to write the round answer file, then the review text quoted as today.
- Round answer file: the writer status path with the extension `classes.txt`.

```text
HEAD <reviewed head>
CLASS F1: <class of the defect> | <path>::<symbol>, <path>::<symbol>
```

Every finding needs one line with a nonempty class and at least one `path::symbol` (symbol `-` for a file without symbols). A file with another `HEAD` counts as empty. A refuted finding needs its line too.

- Churn: round n churns when a file with a HIGH (or P1) in round n also had one in round n-1. The lane stops when the last two rounds both churn (third review at the earliest). Findings without a file never count.

Run record: `round_reviews` (the text of each REQUEST_CHANGES review, in order) and `replan_card` (a path). `native_writer.rs::RESUME_REOPEN_FIELDS` gets `round_reviews`, as it has `round_counts`.

Planner card, written on a churn stop to the status path with the extension `replan.json`: `role` `orchestrate`, `item_key`, `item_keys`, `repo`, `head`, `estimate_tokens` 40000, `reason` `sibling_churn`, `findings` of the last round (`id`, `severity`, `file`, `text`), `reviews` (the last three texts) and `answer_format` (below, as text).

## Call paths

- E1. Fix turn. `Driver` gets `round_answer(record) -> Result<Option<String>, String>`; the default `None` (a driver without artifacts) skips the check. `native_writer_slices.rs` implements it for `Host`: the file content, or empty when absent. After the turn in `resume_review_fix` and in `fix`: with missing lines the same session is resumed once with the missing ids and the format; still missing ends the lane. Native flow: `round_stop` `class_line_missing`, exit 3. Batch steps: `Err("class_line_missing: F2, F3")`. The retry is no new round.
- E2. After a REQUEST_CHANGES verdict (`native_writer_flow.rs`, before `round_stop`; `native_batch_steps_actions.rs::fix`, before the turn): append to `round_reviews`; on churn write the planner card, set `replan_card` and stop with `sibling_churn` (`round_stop`, or `Err("round_stop: sibling_churn")`). No writer turn follows.
- E3. New verb `plangraph replan CARD [--answer FILE] [--out DIR] [--no-launch]` in `rust/plangraph-cli/src/feeder/replan.rs`, wired in `main.rs`. Without `--answer` it spawns the planner (`plangraph.spawner.cli spawn --role orchestrate --card @CARD --prompt-file <brief> --wait 3600`; the brief is the card's item keys, findings, reviews and answer format) and takes the last `json` fence of the run's result text. A run not finished in time prints `planner_pending` with the run id, exit 1; the user reruns with `--answer`.

```json
{"slices":[{"id":"S1","parent":"plangraph:X","title":"","why":"","how":"","done_criteria":"",
  "files":["rust/a/src/b.rs"],"after":[]}]}
```

It refuses (exit 2, nothing written) unless: 1 to 12 slices; unique ids of capitals and digits; every text and `files` nonempty; `parent` in `item_keys` (optional when there is one); `after` names other ids without a cycle; every finding file is in exactly one slice.

It then creates `<parent>-<id>` items in one `SliceKeeper::create_items` call: kind `lane`, `under` and `slice_parent` the parent, the parent's priority, description `Why:` / `How:` plus files and the findings of those files verbatim, `depends_on` the `after` keys. A key that exists with the same title is reported `existing`, so a rerun is safe; another title refuses.

- E4. For each slice with empty `after` the verb writes `<DIR>/<id>.card.json` (`feeder::card`) and `<DIR>/<id>.brief.md` (`feeder::brief` with the default house rules), then claims and starts it through `feeder::spawn` with the adapters the feeder tick uses. A feeder kill switch or a refused claim or start is listed under `refused`; the files stay. `--no-launch` only writes them. `DIR` defaults to the card's directory. It prints one JSON report: `planner_run`, `slices`, `edges`, `launch_cards`, `launched`, `refused`.

## Reuse

`finding_description`, `review_split::valid_diff_path`, `prompt_text::quote`, `writer_artifact_paths`, `SliceKeeper`, `slices.rs::read` (made `pub(crate)`), `feeder::{card, brief, spawn}` and its `Launch` trait.

## Tests

Fake drivers in `native_writer_tests.rs` answer `round_answer`. Existing fix-round fixtures that run the real `Host` write the answer file from Rust, or assert the new stop. No line of an embedded Python fixture changes.

- X1. E1, changed. cargo target pg-spawnd::fix_round::tests::a_round_answer_without_a_class_line_per_finding_is_refused. Asserts B1's refusal: two findings with one line, a stale `HEAD` and a line without a searched place each name the missing ids; a full answer passes. Fails on the base.
- X2. E1, changed. cargo target pg-spawnd::native_writer::tests::stop::a_missing_class_line_resumes_once_then_stops. Asserts B1's stop: one extra resume, then exit 3 with `class_line_missing`. Fails on the base.
- X3. E2, changed. cargo target pg-spawnd::fix_round::tests::two_verdicts_with_a_high_in_one_file_mark_churn. Asserts B2's mark: same file marks churn; a MED, another file and a finding without a file do not. Fails on the base.
- X4. E2, changed. cargo target pg-spawnd::native_writer::tests::stop::the_second_churn_round_stops_the_lane_with_a_planner_card. Asserts B2's stop: three such reviews give two writer fix turns, `sibling_churn` and a card with the last findings and three review texts. Fails on the base.
- X5. E2, changed. cargo target pg-spawnd::native_writer_host::batch_steps_actions::tests::a_churning_batch_refuses_the_next_fix_turn. Asserts B2's stop: the batch path returns the same reason and writes the card. Fails on the base.
- X6. E3, changed. cargo target plangraph-cli::feeder::replan::tests::a_planner_answer_becomes_slices_with_edges_and_launch_cards. Asserts B3's items: a fake keeper gets the items with `depends_on`; a fake launcher gets only the slices without `after`; a rerun creates nothing. Fails on the base.
- X7. E3, changed. cargo target plangraph-cli::feeder::replan::tests::an_answer_that_misses_a_finding_file_or_loops_is_refused. Asserts B4's refusal: nothing is created or written. Fails on the base.

## Non-goals

No change of the review prompt, of the count rule, of the queued replan jobs or of rounds started by a separate run. The verb does not close a pull request or release the stopped lane's claim.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A fix turn without a class line per finding is not accepted. | X1 X2 |
| B2 | E2 | The second churn round in a row stops the lane and leaves a planner card. | X3 X4 X5 |
| B3 | E3 | A planner answer becomes slice items, edges and started first slices. | X6 |
| B4 | E3 | An incomplete or cyclic answer changes nothing. | X7 |

`docs/native-codex-writer.md` gets the answer file, both stop reasons and the card; `docs/keeper-operations.md` gets the verb. The card's `check_cmd` passes.
