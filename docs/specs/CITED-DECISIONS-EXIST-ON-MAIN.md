# CITED-DECISIONS-EXIST-ON-MAIN

- plan_source. keeper item plangraph:CITED-DECISIONS-EXIST-ON-MAIN. Source digest SHA-256 01d527aea10b2fa6dd4dad9facb9cab265e1393676c8c9b531f960333adfb5ed (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 4a1b7598c86c4b127d03bee41ac557c708fb339b9e82fc7db1f130ea14cf857a
- tree SHA-256. b03ba8365b0ddb24a31557a65c8030b842dd0a0740673dbe2215b0c9fb376b4e
- evidence_after_deploy. `plangraph land-train arm --pr N --data-repo DIR` refuses a pull request whose trailer cites an id without a row and names it, and the finding `decisions.pr-stuck` appears for a data pull request held open for an hour.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A pull request is armed only when every decision id its commits cite has a row on main of the decisions log, a data pull request cannot drop or change a row, and a stuck row pull request is reported.

## Decision sources

At the base: the commit gate checks `Gate-Edit` and `Test-Removal` ids for their shape only (`docs/ci-gate.md`, "Known limits"); the log is `router/docs/decisions-log.md` of the private data repository (`land/finish_row.rs::DECISIONS_LOG`), which public CI cannot read; `land/go_collect_cli.rs::decision_ledger` already reads it at the forge's main; arming is a `gh` command of the controller. `PLANGRAPH_DECISIONS_REPO` names the data checkout.

Decided:

1. **Cited ids** are the `D-<n>` in the values of the trailers `Gate-Edit`, `Python-Edit`, `Test-Removal` and `GO` of the commits of a range. A `Python-Edit: port ...` value without an id cites nothing. A row exists when a line of the log at the forge's main starts with `| D-<n> |`.
2. `plangraph decisions cited --repo DIR --base REV --head REV --data-repo DIR` exits 0, or 1 naming each missing id with its commit and trailer, or 2 when the log cannot be read.
3. `plangraph land-train arm --pr N --repo DIR --data-repo DIR` reads the pull request's base and head, runs that check and only on exit 0 runs `gh pr merge N --auto --merge --match-head-commit <head>`. An unreadable log arms nothing. The operating model names this as the only way to arm. Public CI gets no check.
4. `plangraph decisions log-check --repo DIR --base REV --head REV` refuses a range in which a row line of base is missing or changed at head; the files `router/docs/decisions-log*.md` count together, so a row may move to an archive unchanged. New rows pass. The data repository's own check calls this command; adding that call there is a live step in that repository.
5. **Stuck rows.** The check `decisions.pr-stuck` (every 10 minutes, to overseer) reports each open pull request of the data repository that changes a log file and was opened more than 60 minutes ago, with its number and whether it is in conflict. One finding per pull request.

## State and ownership

The data repository owns the log. Nothing here writes it. The finding store of oversight owns the findings.

## Call paths

- E1. `plangraph decisions cited` and `land-train arm`.
- E2. `plangraph decisions log-check`.
- E3. The oversight runner's `decisions.pr-stuck`.

## Reuse

`go_collect_cli.rs` for the forge main and drift refusal, `finish_resume.rs::taken` for the row test, the trailer reader of `land/cut_gate.rs`, the `Github` trait of `ci_watch/github.rs`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::decisions::tests::an_id_without_a_row_is_refused_and_named. Asserts B1's refusal and a passing row, over all four trailers.
- X2. E1, changed. cargo target plangraph-cli::land::arm::tests::an_unreadable_log_or_a_missing_row_arms_nothing. Asserts B2's exit 2 and 1 and that `gh` was not asked to merge.
- X3. E2, changed. cargo target plangraph-cli::decisions::tests::a_dropped_or_edited_row_is_refused_and_an_added_one_passes. Asserts B3's three cases and the move to an archive.
- X4. E3, changed. cargo target plangraph-cli::oversight::checks::decision_prs::tests::a_row_pull_request_open_61_minutes_is_a_finding. Asserts B4's 59 and 61 minutes, conflict and other files.

## Non-goals

No change to `tools/ci_commit_gate.py`, no check in public CI, no repair of the log, no automatic merge of data pull requests.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A cited id without a row is refused and named. | X1 |
| B2 | E1 | An unreadable log refuses at arming. | X2 |
| B3 | E2 | A data change that drops or edits a row is refused. | X3 |
| B4 | E3 | A row pull request open for 61 minutes gives a finding. | X4 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`, plus the added call in the data repository's check.
