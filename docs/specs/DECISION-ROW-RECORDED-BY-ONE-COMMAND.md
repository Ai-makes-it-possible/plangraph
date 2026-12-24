# DECISION-ROW-RECORDED-BY-ONE-COMMAND

- plan_source. `plangraph:DECISION-ROW-RECORDED-BY-ONE-COMMAND`, owner order of 2026-12-24 16:42 UTC. SHA-256 de6e6be0c6d41c7412b405e5acd2a5c03f1254036768f44f0e240781d1426a8b (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 2a35ab827be495ac7b982638e20232ef13fc75d38e490538e52d9c337d83bbfa
- tree SHA-256. e95d2151439171aa2c9f1dbd62058ee36dd26fb314fae9375071f5244c3788a9
- evidence_after_deploy. Three rows recorded with the command, each id with its commit on `main` of the data repository; then `drow.sh`, `rowkeep.sh` and `rowcheck.sh` are gone from both session folders.

## Dispatch prerequisites

- Held at dispatch false
- Item plangraph:DECISIONS-INDEX

## Objective

`plangraph decision record --project NAME --by NAME --text TEXT [--why TEXT] [--data-repo DIR]` writes one row into `router/docs/decisions-log.md` of the data repository. It reserves the next free id, checks the row, publishes it through a pull request and waits. It prints `D-N on main <commit>` and exits 0, or `D-N not on main: <reason>` and exits 1. `--data-repo` defaults to `PLANGRAPH_DATA_REPO`; with neither it exits 2.

## Decision sources

- Decided: the row is `| D-N | project | text | by | why |`, inserted with `finish_row::insert_row` as the newest entry. `why` may be empty.
- Decided: each of project, by, text and why passes `finish_row::plain_text` (one line, no `|`, no `GO-KEYS`, no `NO GO`). It is refused, not escaped: a GO row is written by the landing commands only. Project must match `[A-Za-z0-9._-]{1,64}`.
- Decided: the check of the finished log is the rule of the readers: exactly one line starts with `| D-N |` (the line form of `keeper/evidence_decisions.py`), outside code fences, and it splits into the five cells given. A row that fails is not published.
- Decided: an id is reserved by creating the ref `refs/decision-ids/D-N` on the data remote with `git push --force-with-lease=refs/decision-ids/D-N:`, which succeeds only when the ref does not exist. N starts at the larger of `finish_row::next_decision` of the log and one above the highest reserved ref. After a refused creation it reads the refs again and reuses a reservation that holds its own SHA-256, else it takes N+1.
- Decided: the reservation is a commit on the empty tree whose message is the SHA-256 of project, by, text and why. A second call with the same four values reuses that id, and when the row is already on `main` it only prints it. So a restart at any point ends with one row.
- Decided: when `main` moved and the branch `decision/D-N` no longer equals `insert_row(main log, row)`, the command rebuilds its own branch from the new `main`. It never edits or removes another row. When `main` holds D-N with another text, it reserves a new id.
- Decided: the pull request carries the decisions index, because `land_row` writes it in the same commit (item DECISIONS-INDEX). A rebuilt branch gets a rebuilt index. When a step of `land_row` fails and `main` already holds the row, the call prints it and exits 0.
- Decided: from the reservation of D-N to the read-back the command holds `crate::atomic::lock` on `decision-D-N` in the data repository's common Git directory, so identical calls never publish at once; the second then reads `main` again and only prints the row. Under the lock it deletes a local `decision/D-N` that a killed call left, and takes a remote one whose log equals `insert_row(main log, row)` to `merge_pr_checked` without building it again.
- Decided: it waits at most 30 minutes for the checks. After that it exits 1 and names the pull request; the same call later goes on with it.

## State and ownership

- The log on `main` of the data repository is the record. The reservation refs on its remote are the only other state. No local state file.
- The command pushes only `decision/D-N` and `refs/decision-ids/D-N`, never `main`.

## Call paths

- E1. `main.rs` dispatches `decision record` to `decision_record::run(args, host)`: check the four values, fetch, find or make the reservation, build and check the log, then `land::finish_data::land_row` and read `main` back.

## Reuse

- `land::finish_row::{next_decision, plain_text, insert_row, DECISIONS_LOG}`.
- `land::finish_data::{land_row, merge_pr_checked, close_open_pr}` and the `land::finish::Host` trait with `RealHost`. Today they take a `Finish` and write "GO row" titles. Change them to take the data they use (data repository, workflow, deadline, title, body) and let the landing callers pass what they pass today. Their behaviour does not change.
- The row checks above replace no reader. `keeper_policy/refresh_preview/decision_row.rs` and CITED-DECISIONS-EXIST-ON-MAIN, named by the item, are not on `main`.

## Non-goals

- Editing, withdrawing or superseding a row; the changelog.
- A second writer of the index.
- Recording a decision in the Keeper.
- Changing how landing commands pick ids. A collision with them is handled by the rule above.

## Tests

In `rust/plangraph-cli/src/decision_record_tests.rs`, with a real bare Git remote and a fake `Host` for GitHub. All fail today, because the module does not exist.

- X1. E1, changed. cargo target plangraph-cli::decision_record::tests::two_calls_at_once_get_two_ids_and_both_rows_land. Asserts B1's two ids, with the second call started while the first branch is open, and `decisions index --check` passing on both published branches.
- X2. E1, changed. cargo target plangraph-cli::decision_record::tests::a_refused_row_is_not_published. Asserts B2's refusal: no ref, no branch, no pull request.
- X3. E1, changed. cargo target plangraph-cli::decision_record::tests::a_restart_in_the_middle_ends_with_one_row. Asserts B3's single row after a stop after the reservation, after the push and after the merge.
- X4. E1, changed. cargo target plangraph-cli::decision_record::tests::a_pipe_or_line_break_is_refused. Asserts B4's refusal for each of the four values.
- X5. E1, changed. cargo target plangraph-cli::decision_record::tests::two_identical_calls_at_once_end_with_one_row. Asserts B6's single reservation and single row, with the second call started while the first waits for its checks and the row is not on `main`; both print the same id.

## Acceptance

Command for X1 to X5: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- decision_record land:: decisions_index`. The landing tests must still pass: same command with the filter `land::`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Two calls at the same time get two ids and both rows are on main. | X1 |
| B2 | E1 | A row the readers would refuse is not published. | X2 |
| B3 | E1 | A restart ends with one row. | X3 |
| B4 | E1 | A pipe sign or a line break is refused. | X4 |
| B6 | E1 | Two identical calls at the same time end with one row. | X5 |
| B5 | E1 | Three live rows are recorded and the three scripts are removed. | judged: needs the live data repository / three ids are on main and both folders hold none of the scripts / `plangraph decision record` output and `ls` of the two folders |
