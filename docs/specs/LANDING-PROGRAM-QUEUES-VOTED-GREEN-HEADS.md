# LANDING-PROGRAM-QUEUES-VOTED-GREEN-HEADS

- plan_source. `plangraph:LANDING-PROGRAM-QUEUES-VOTED-GREEN-HEADS`, owner order of 2026-12-24 16:42 UTC, rule D-7658. SHA-256 cf9fe2af5edb1996dc350646e5775056a07d43672a75ed8ef05ffe470fd82258 (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. cb959f5cab0694367d3ca32d655377eae736d8afa6eb2ea331c7d10c5964d371
- tree SHA-256. 2e729f237a562f8fe72486728d3180a729fb951aa69904a9521330291aeebe8d
- evidence_after_deploy. One day of `~/.local/state/plangraph/land-queue/shadow.jsonl` beside the hand scripts, both lists compared and every difference named; then three pull requests that reached `main` with no script running, each with its `queued` line; `pipe.py`, `goauto.py` and `gate.sh` are gone from the computer that ran them.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A user timer on the keeper host runs `plangraph land-queue tick` each minute. The tick puts every open pull request that passes the rule below into the GitHub merge queue. No session and no script does it.

A head is queued only when all of this holds. Each failed line is one refusal word, and a pull request lists all its refusals.

| Refusal | Rule |
|---|---|
| `draft` | The pull request is a draft. |
| `parked` | It has the label `parked`. |
| `base` | Its base branch is not `main`. |
| `no-item` | It names no plan item, or a key it names is not in the Keeper. Keys come from the commit trailers `Plan-Item:` and `Plan-Item-Part:`, else from those lines in the body. A free mention does not count. |
| `no-vote` | No review of a family outside the writer families on exactly this head has 0 HIGH findings. |
| `high` | A review of an outside family on exactly this head has a HIGH finding. |
| `ci` | A required check of `main` is red, pending or absent on this head. |
| `gate-sentence` | It changes a gate path, or loses or renames a Rust test, and no counting review says so (see below). |
| `main-red` | `land::main_state::admit` refuses. A body line `EXCEPTION:main-red-fix` is passed to it as the exception. |
| `queue-full` | It changes code and 3 code pull requests are already queued. A pull request whose paths pass `ci_docs_only::spec_only_paths` is not code and is not capped. |
| `queued-before` | The program queued this head once and it is no longer in the queue. |

The tick never removes a queue entry and never cancels or reruns a run.

## Decision sources

- D-7658 is the rule. The item text states it; the writer does not need the three scripts to build. The day in shadow compares the result with them.
- D-7449: at most 3 code pull requests in the queue; never cancel or rerun a merge-group run.
- Decided: the command is `plangraph land-queue tick`. `plangraph landing` stays as it is.
- Decided: the mode comes from `PG_LAND_QUEUE_MODE`. Only the value `act` enqueues. Every other value, and no value, is the shadow. The switch after the shadow day is one line in the env file, no code change.
- Decided: votes are read where `pull_requests_reviews::Store` reads them on the computer that runs the tick: run records and stored approvals. A vote that exists only on another computer does not count. A record of one part of a split review does not count; the stored approval of the whole review does. A family that is not recorded is no vote.
- Decided: writer families come from `writer_families::writer_families` over merge base to head, after `git fetch origin pull/N/head`.
- Decided: pull requests are judged oldest number first, so a free place goes to the oldest one.

## State and ownership

- GitHub owns the queue. The program reads it at each tick, so a restart never queues a head twice.
- `~/.local/state/plangraph/land-queue/queued.json` holds `{pr, head, at}` of each head the program queued. A missing file is empty. A file that cannot be parsed is an unreadable source.
- `~/.local/state/plangraph/land-queue/last.json` holds the last tick: time, mode, unreadable sources, and per pull request its refusals or `queued`.
- In the shadow, the tick appends the same object as one line to `shadow.jsonl`, and adds `in_queue` per pull request, so a head the scripts queued is still judged.
- Unreadable sources are: the pull request list, the queue, the required checks, the Keeper item list, the run records, the main state, `queued.json`, the gate path table. When one of them cannot be read the tick queues nothing. When only one pull request's commits, paths or checks cannot be read, that pull request is refused and the others go on.

## Gate sentence

A change of a gate path or a lost Rust test needs, in the answer of a counting review of this head, one line `NO-CHECK-WEAKENED: <paths and test names>` that names every changed gate path and every lost test. Gate paths are the `GATE_PATHS` table of `tools/ci_commit_gate.py` on `origin/main`. Lost tests are what `ci_select::test_loss::losses` returns. `skills/review/SKILL.md` gets one sentence that tells the reviewer to write this line.

## Call paths

- E1. `rust/plangraph-cli/src/main.rs` dispatches `land-queue` to `land_queue::run`. `land_queue::run` collects the input, calls `land_queue::judge::judge` (no I/O), writes the state files and, in mode `act`, calls `pull_requests_github::enqueue` with the pull request node id and `expectedHeadOid` = the judged head. It writes `queued.json` after GitHub accepted. A refused enqueue is one line in `last.json` and is listed as unreadable source `enqueue`.
- E2. `plangraph oversight run --check landing.queue` (`oversight/checks/land_queue.rs`) reads `last.json`. It raises one alarm while the last tick names an unreadable source, or while the file is older than 10 minutes. The runner's dedup keeps it to one alarm, and it clears by itself.
- E3. `deploy/systemd/plangraph-land-queue.timer` starts the service each minute. The unit follows `plangraph-pull-requests.service` (env file, working directory). `deploy/manifest.toml` lists it for `hosts = ["keeper"]`.

## Reuse

- `pull_requests_github::{open_pulls, merge_queue}`; add the node id to the `LIST` query and `Pull`.
- `pull_requests`: `items`, `repository`, the token handling.
- `pull_requests_reviews::Store`, `review::part_report::findings`, `review::gate::approved`, `review_text::{record_answer, completed_seat_verdict}`, `writer_families::{writer_families, keeper_families}`.
- `oversight::checks::ready` `ready_gate::{required_checks, gates}`; only `Gate::Green` passes.
- `land::main_state::admit`, `land::main_gh::{answer_for, repo_and_ledger, MATRIX}`. This is the code of LAND-FREEZE-ON-RED-MAIN; build no second judgement. LAND-ONE-MERGE-AUTHORITY has no code on `main` to reuse.
- `ci_docs_only::{committed_paths, spec_only_paths}`, `gate_path_tables::literal_table`. Add `gate_path_tables::gate_paths(source)` and let `read_gate_paths` call it.
- The Keeper item list as `oversight/checks/run_failures.rs` reads it (`feeder::SlowKeeper`, `snapshot?fmt=json&fields=state&blocks=items`).

## The other part of the program

LANDING-PROGRAM-STOPS-RUNS-NOBODY-NEEDS adds a step to this tick that stops test runs nobody needs. This item owns the command, reading pull requests and queue, judging, enqueueing, the state files, the timer and the alarm. It stops no run.

## Open points

- O1. The text of the gate sentence is not fixed by the item. Options: (a) the line `NO-CHECK-WEAKENED:` above; (b) any answer text that says no check became weaker, read by a person. Default (a).
- O2. Two outside reviews of one head disagree. Options: (a) one HIGH from any of them refuses; (b) one clean review is enough. Default (a).
- O3. A head left the queue without merging, for example after a failure that another head of its group caused. Options: (a) it is queued again only with a new head; (b) it is queued a second time. Default (a), because the program must not repeat a red merge run each minute.

## Tests

X1 to X6 are in `rust/plangraph-cli/src/land_queue/tests.rs`, X7 in `rust/plangraph-cli/src/oversight/checks/land_queue_tests.rs`. They use stored GitHub answers, a real Git repository for paths and trailers, and stored review records. All fail today, because the modules do not exist.

- X1. E1, changed. cargo target plangraph-cli::land_queue::tests::each_refusal_names_its_reason. Asserts B1's refusals: no item, unknown item, vote on another head, HIGH 1, vote of a writer family, red CI, missing CI, draft, parked, other base, red main.
- X2. E1, changed. cargo target plangraph-cli::land_queue::tests::a_gate_path_or_renamed_test_needs_the_sentence. Asserts B2's three cases: no line refused, a line that misses one path refused, a line that names all queued.
- X3. E1, changed. cargo target plangraph-cli::land_queue::tests::a_fourth_code_pull_request_waits_and_a_spec_one_does_not. Asserts B3's cap.
- X4. E1, changed. cargo target plangraph-cli::land_queue::tests::the_complete_head_is_queued_once_also_after_a_restart. Asserts B4's single enqueue: a second tick with the entry in the queue, and one with the entry gone and only `queued.json` left.
- X5. E1, changed. cargo target plangraph-cli::land_queue::tests::an_unreadable_source_queues_nothing. Asserts B5's rule once per unreadable source.
- X6. E1, changed. cargo target plangraph-cli::land_queue::tests::the_shadow_enqueues_nothing_and_logs_the_same_judgement. Asserts B6's shadow.
- X7. E2, changed. cargo target plangraph-cli::oversight::checks::land_queue_tests::one_alarm_for_an_unreadable_source_or_a_silent_tick. Asserts B7's single alarm and its clearing.

## Non-goals

- Stopping, cancelling or rerunning runs.
- Asking for reviews, fixing red checks, rebasing branches.
- Deleting the hand scripts from the repository: they are not in it. Deleting them where they run is a live step after the shadow day.
- A change of branch protection or of the queue settings.

## Acceptance

Command for X1 to X7: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- land_queue`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Each unfit head is refused with its reason. | X1 |
| B2 | E1 | A gate change or lost test is queued only with the sentence of the review. | X2 |
| B3 | E1 | No fourth code pull request enters the queue. | X3 |
| B4 | E1 | The complete head is queued exactly once, also after a restart. | X4 |
| B5 | E1 | An unreadable source queues nothing. | X5 |
| B6 | E1 | The shadow enqueues nothing and logs what it would queue. | X6 |
| B7 | E2 | One alarm while the tick cannot read or does not run. | X7 |
| B8 | E3 | One day of shadow names the same heads as the scripts. | judged: the scripts run outside the repository / every head a script queued is eligible or queued in the log and every other difference is named / `shadow.jsonl` beside the log of the scripts |
| B9 | E3 | Three pull requests land with no script running. | judged: needs the real queue / three merged pull requests have a queued line and no script process runs / `journalctl --user -u plangraph-land-queue` |
