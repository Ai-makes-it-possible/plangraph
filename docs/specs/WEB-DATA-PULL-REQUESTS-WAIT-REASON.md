# WEB-DATA-PULL-REQUESTS-WAIT-REASON

- plan_source. Batch brief ui-3 (the owner's web view batch), section plangraph:WEB-DATA-PULL-REQUESTS-WAIT-REASON.
- base commit. f953aecd96a9b63da2d524a0aa95a4b44593589d
- card SHA-256. e49934f47f25f875f7d08cd86ef17b894dc80d960ba12ecf08813c52b5c2d0e2
- tree SHA-256. c4fd7df4c5d52bfbc606a46e1f0b194caf433acfb1dd37b66729c5483640b746
- evidence_after_deploy. A `pull-requests.json` written by the timer on the controller with `error` null and no `unknown` caused by token rights.

## Objective

The published data lists every open pull request with the one reason it waits for.

## Decision sources

The batch brief. Decisions taken by the writer:

- Order: `in_queue`, `draft`, `conflict`, `check_failed`, `finding_open`, `review_missing`, `checks_running`, `decision_missing`. `unknown` names the query whose failure leaves the order open. A failed commit listing only falls back to the body for `items`.
- A review is complete by the two existing rules: an exact-head ACCEPT receipt that the accept gate still counts (`ready.rs`), or a passing stored approval of the head or an ancestor (`review_gate.rs`) with one reviewer family outside the writers (D-7449) and at most 300 changed lines after it.
- `finding_open` needs a REQUEST_CHANGES of exactly this head and no exact-head acceptance. Its count is the distinct HIGH and MED lines of the seat answers, or null when no answer is stored.
- The queue place is read by GraphQL through the existing `gh` client; REST does not report it.
- Checks are all check runs and commit statuses of the head, the newest report per name.
- `mergeable` still being computed gives `unknown` (`mergeability`), never `decision_missing`.
- `detail` is a string or null. `head` is the commit, `base` the branch name.

## State and ownership

The command writes only `--out`, by a temporary file in the same folder and a rename, mode 0644. `GH_TOKEN` comes from `PLANGRAPH_GH_TOKEN_FILE` and is never stored. All GitHub calls share a 60 second limit. When the list cannot be read the previous rows and `last_good_at` are kept, `error` is set and the exit code is 1.

## Call paths

E1. `rust/plangraph-cli/src/main.rs` verb `pull-requests` into `pull_requests::run`. E2. `deploy/systemd/plangraph-pull-requests.timer` every 2 minutes.

## Reuse

`rust/plangraph-cli/src/ci_watch/github.rs::Gh`; `oversight/checks/ready.rs` receipts; `review_gate.rs` check; `review_part_report.rs` findings; `wait_ci_rollup.rs` failed conclusions; `rust/worker-core/src/review_text.rs::completed_seat_verdict`; `atomic::stage_replacement`.

## Tests

`cargo test -p plangraph-cli --lib pull_requests`: one test per waits_for code through `collect` with recorded answers and real stored records, two order tests inside the in_queue, draft and conflict cases, `one_failed_query_leaves_only_its_pull_request_unknown`, `an_unreadable_list_keeps_the_last_good_one_and_its_time`, `an_interrupted_write_leaves_the_old_file`.

## Non-goals

The new web interface; serving the file; reading review results from other hosts that left no record here.

## Acceptance

The card's `check_cmd` passes, and on the controller the timer's file lists every open pull request with a reason that matches GitHub.
