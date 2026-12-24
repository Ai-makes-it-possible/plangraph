# CITED-DECISIONS-EXIST-ON-MAIN

- plan_source. keeper item plangraph:CITED-DECISIONS-EXIST-ON-MAIN. Source digest SHA-256 01d527aea10b2fa6dd4dad9facb9cab265e1393676c8c9b531f960333adfb5ed (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. 3804337df64815edd812842889e2be99e683214b1ad7dbd7ed172871c0204a4d
- tree SHA-256. 6e197168220eade89941fda8fab75339113c1c27171ed71a29f02daa677045e6
- evidence_after_deploy. `plangraph land-train arm --pr N --repo DIR --data-repo DIR` refuses a pull request whose trailer cites an id without a row and names it, arms one whose cited ids all have rows, and the finding `decisions.pr-stuck` appears for a data pull request held open for an hour.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A pull request is admitted only when every decision id its commits cite has a row on main of the decisions log, a data pull request cannot drop or change a row, and a stuck row pull request is reported.

## Decision sources

At the base: the commit gate checks `Gate-Edit` and `Test-Removal` ids for their shape only (`docs/ci-gate.md`, "Known limits"); the log is `router/docs/decisions-log.md` of the private data repository (`land/finish_row.rs::DECISIONS_LOG`), which public CI cannot read; `land/go_collect_cli.rs::decision_ledger` already reads it at the forge's main; arming is a `gh` command of the controller. `PLANGRAPH_DECISIONS_REPO` names the data checkout.

Decided:

1. **Cited ids** are the `D-<n>` in the values of `Gate-Edit`, `Python-Edit`, `Test-Removal` and `GO` in the trailer block of each commit of a range. The block is what `tools/ci_commit_gate.py::_trailer_block_lines` reads; its Rust twin `writer_changelog.rs::trailers` is made `pub` and its private module `pub mod` in `worker-core/src/lib.rs`, so body prose cites nothing. A `Python-Edit: port ...` value without an id cites nothing.
2. **One lookup**, `decisions.rs::row`: a row exists when a line of any `router/docs/decisions-log*.md` at the forge's main of the data repository starts with `| D-<n> |`. The admission paths below use it. Rows are append-only: a correction or supersession is a new row that names the old id.
3. `plangraph decisions cited --repo DIR --base REV --head REV --data-repo DIR` exits 0, or 1 naming each missing id with its commit and trailer, or 2 when a revision does not resolve to a commit, the range cannot be listed or the log cannot be read. A failed step is never empty.
4. **Two paths admit a pull request**, both through that one function. (a) By hand: `plangraph land-train arm --pr N --repo DIR --data-repo DIR` takes `OWNER/NAME` from DIR's `origin`, reads target, base and head with `gh pr view`, fetches both commits and checks `base..head`. It refuses a target other than `main` and required checks that are not green, so no auto-merge stays pending; then it runs `gh pr merge N --repo OWNER/NAME --merge --match-head-commit <head>`. A head moved before that is refused by the forge, and a queued pull request leaves the queue when its head changes. (b) The batch merge of `tools/merge_batch_land.py:696` already calls `plangraph fast-checks --require-merge-candidate HEAD` before it merges; that Rust check now runs the lookup on `origin/main..HEAD` with `PLANGRAPH_DECISIONS_REPO`, and refuses a cited id without a readable row. The operating model names both. Public CI gets no check.
   `plangraph decisions log-check --repo DIR --base REV --head REV` refuses a range in which a row line of base is missing or changed at head in the same file, so no row can move to another file: `go_collect_cli.rs` (GO approvals) and `close_on_decision` read only the primary log. Moving rows to an archive is not covered. New rows pass. Calling it from the data repository's check is a live step there.
5. **Stuck rows.** The check `decisions.pr-stuck` (every 10 minutes, to overseer) reports each open pull request of the data repository that changes a log file and was opened more than 60 minutes ago, with its number and whether it is in conflict. One finding per pull request.

## State and ownership

The data repository owns the log. Nothing here writes it. The finding store of oversight owns the findings.

## Call paths

- E1. `plangraph decisions cited`, `land-train arm` and `fast-checks --require-merge-candidate`.
- E2. `plangraph decisions log-check`.
- E3. The oversight runner's `decisions.pr-stuck`.

## Reuse

`go_collect_cli.rs` for the forge main and drift refusal, `finish_resume.rs::taken` for the row test, `writer_changelog.rs::trailers`, the `Github` trait of `ci_watch/github.rs`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::decisions::tests::an_id_without_a_row_is_refused_and_named. Asserts B1's refusal over all four trailers, a passing row, an archived row, and the same id as body prose citing nothing.
- X2. E1, changed. cargo target plangraph-cli::land::arm::tests::only_a_checked_pinned_head_is_queued. Asserts B2's single merge call for a valid range, and none for a missing row, an unreadable log, a missing object, a failed range read, a moved head, another target or pending checks.
- X3. E2, changed. cargo target plangraph-cli::decisions::tests::a_dropped_or_edited_row_is_refused_and_an_added_one_passes. Asserts B3's dropped, edited and added rows, and that a row moved to an archive file is refused.
- X4. E3, changed. cargo target plangraph-cli::oversight::checks::decision_prs::tests::a_row_pull_request_open_61_minutes_is_a_finding. Asserts B4's 59 and 61 minutes, conflict and other files.
- X5. E1, changed. cargo target plangraph-cli::fast_checks::lane_gate::tests::a_cited_id_without_a_row_is_not_admitted. Asserts B1's refusal on the batch merge's path.

## Later

The `tested-ff` landing mode pushes `main` past both paths and is not in use (`docs/ci-gate.md`).

## Non-goals

No change to `tools/ci_commit_gate.py`, no check in public CI, no repair of the log, no automatic merge of data pull requests.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A cited id without a row is refused and named, on both admission paths. | X1 X5 |
| B2 | E1 | An unreadable log or range refuses at admission. | X2 |
| B3 | E2 | A data change that drops or edits a row is refused. | X3 |
| B4 | E3 | A row pull request open for 61 minutes gives a finding. | X4 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`, plus the added call in the data repository's check.
