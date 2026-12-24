# OVERSIGHT-SESSIONS-WAITING-REPORTED-WITHIN-THE-HOUR

- plan_source. `plangraph:OVERSIGHT-SESSIONS-WAITING-REPORTED-WITHIN-THE-HOUR`, owner order of 2026-12-24 about 17.10 UTC. SHA-256 681921590a98d49baee868705596e82daa036ca0eb2a0f2090aee8f2bfa4d78f (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 15db0189a54174d5ebc3f6db9c1df812b4a1598c4a14b3ca20faa5d831f70517
- tree SHA-256. f8da9b89497540b22aaa8b0fe2d87881945f85f5fb4f1b1dcb20ef6f1b00e41d
- evidence_after_deploy. The check runs on its timer on the keeper host (`plangraph oversight run --check sessions.waiting` shows its last result), and one session made idle on purpose is reported within 60 minutes after it crossed the limit.

## Dispatch prerequisites

- Held at dispatch false

## Objective

A new oversight check `sessions.waiting` reports two things.

1. A project that has open unblocked items and no working session in the last 60 minutes, with the time and kind of its last activity.
2. A line under `For the overseer` in a state file that asks something, has no answer and is older than 60 minutes, with file and line number.

## Decision sources

- Decided: open unblocked items are the project's `items` group of the Keeper's ready answer (`ready?fmt=json&agent=1&all=1`: stored state `open`, dependencies satisfied, nothing that waits on the operator) and its items in state `claimed` or `running`. Dependency-blocked, `parked`, `needs_input`, `waiting` and `failed` items do not count.
- Decided: a project is working when one of these is at most 60 minutes old: a Keeper item of the project with a newer `updated_at` (the state change), a run record with an `item_key` of the project (file time, the run), a commit in the checkout of a census session of the project (the commit). Transcript writes do not count.
- Decided: a session belongs to the project that `[resume.projects]` of the site file names for its role, else to the project whose name equals the repository name of the `origin` of its working folder. A session with neither belongs to none.
- Decided: a question is a list line in the section `## For the overseer` (up to the next heading) that ends with `?`, starts with `Q-`, or contains `| default `.
- Decided: it is answered when the line, or an indented line below it, contains `ANSWER:`. A removed line is closed.
- Decided: the age of a question is counted from a leading stamp `YYYY-MM-DDTHH:MMZ` on the line, else from the first time the check saw the same file and line text. The check keeps these first times in its own data.
- Decided: the state files are the glob list `state_files` of a new site table `[sessions_waiting]`. An empty or missing list is reported as unreadable, not as no questions.

## State and ownership

- The session census stays in `oversight/checks/sessions.rs`. `Session` gets the field `cwd`. No second census.
- The check writes only its finding and its own data (first-seen times). It changes no state file and no Keeper item.
- Signals: subject `project:NAME` and `question:FILE:HASH`, so one case is one finding, and it clears when the case ends.
- An unreadable state file, session list, checkout, run folder or Keeper answer makes the observation blind and not complete. A project is never reported as quiet or as idle from missing data.

## Call paths

- E1. `plangraph oversight run --check sessions.waiting`, and the timer of the other checks, call `sessions_waiting::evaluate`, which reads the inputs and calls the pure function `judge(projects, activity, questions, paused, now)`.
- Row in `checks.toml`: `id = "sessions.waiting"`, `signal = "open work without a working session, or an unanswered question"`, `algorithm = "threshold"`, `period = 600`, `hosts = ["keeper"]`, `to = ["overseer"]`, `dedup = "sessions.waiting:<host>:<subject>"`, `urgent = 2`, `clear_after = 1`.

## Reuse

- `sessions::read_sessions` and its `local.rs` reader.
- The Keeper snapshot read of `oversight/checks/run_failures.rs`, with `fields=state,updated_at,project&blocks=items`, and the ready answer named above.
- `ci_watch::github::repository` for the name of an `origin` remote; `site::config::SiteConfig::load`.

## Open points

- O1. The item says the pause is an existing project setting. The repository has no project pause, in the site file, the Keeper config or the Keeper. Options: (a) a table `[projects.NAME]` with `paused = true` in the site file of the computer that runs the check; (b) a pause field on the Keeper project, which needs a Keeper schema change in Python and is frozen; (c) another file the owner names. Default (a). If the owner means a setting that exists outside this repository, the check reads that one and the table is not added.

## Tests

In `rust/plangraph-cli/src/oversight/checks/sessions_waiting_tests.rs`, with a fake probe, stored Keeper answers and a real Git repository. All fail today, because the module does not exist.

- X1. E1, changed. cargo target plangraph-cli::oversight::checks::sessions_waiting_tests::an_idle_project_with_ready_items_is_reported_with_its_last_activity. Asserts B1's report for an eligible item stored as `open`.
- X2. E1, changed. cargo target plangraph-cli::oversight::checks::sessions_waiting_tests::paused_blocked_and_recent_projects_are_not_reported. Asserts B2's silence: paused, only dependency-blocked `open` items, and a commit, a run or a state change 59 minutes ago, each alone.
- X3. E1, changed. cargo target plangraph-cli::oversight::checks::sessions_waiting_tests::an_old_unanswered_question_is_reported_with_file_and_line. Asserts B3's report at 61 minutes, and none for an answered one or one of 59 minutes.
- X4. E1, changed. cargo target plangraph-cli::oversight::checks::sessions_waiting_tests::an_unreadable_input_is_blind_never_quiet. Asserts B4's blind result for a state file, the session list and the Keeper.

## Non-goals

- Answering a question, waking or starting a session.
- A change of `session.silent` or `session.expected`.
- Sessions of other computers. Their work is seen only through Keeper state changes and run records.

## Acceptance

Command for X1 to X4: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- sessions_waiting`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An idle project with open unblocked items is reported with its last activity. | X1 |
| B2 | E1 | A paused, a blocked and a working project are not reported. | X2 |
| B3 | E1 | An unanswered question older than 60 minutes is reported with file and line. | X3 |
| B4 | E1 | A missing input is reported as unreadable. | X4 |
| B5 | E1 | A session made idle on purpose is reported within 60 minutes after the limit. | judged: needs the live computer / a finding with the project appears before 120 minutes of idleness / `plangraph oversight run --check sessions.waiting` |
