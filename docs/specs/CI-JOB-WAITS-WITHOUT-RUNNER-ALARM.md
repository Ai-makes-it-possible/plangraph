# CI-JOB-WAITS-WITHOUT-RUNNER-ALARM

- plan_source. `plangraph:CI-JOB-WAITS-WITHOUT-RUNNER-ALARM`, survey of 2026-12-23. SHA-256 e744fc93f4522333e881b4a32b117d6853857790c8d6c0550350d95b01f65310 (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 17155986a9f2267de29598bb16032b73aa4753adaab1b107175ec82249ac6875
- tree SHA-256. 40c65034609e2867eb11aaf3917d76f6f6057fa9bc02efbb39e1542ca0cbbd8c
- evidence_after_deploy. One run of `plangraph runner waiting` on the Keeper computer over all owners, and the last result of `plangraph oversight run --check ci.waiting`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

`plangraph runner waiting` reads every repository of the owners in the site file and prints one line per CI job that no runner takes: `<repository> <workflow file> <labels> <age or ->`. Exit 0 with none, 1 with a case, 2 when something cannot be read, naming the repository. An hourly check gives a case seen twice to the findings inbox.

## Decision sources

- Decided: the owners are `owners` of a new site table `[ci_waiting]`. An empty list is exit 2.
- Decided: repositories come from `user/repos?affiliation=owner,organization_member`, filtered by owner; archived ones are skipped. A listed owner with no repository is exit 2.
- Decided: **waiting job**: a job with status `queued` and created more than 60 minutes ago, of a run in status `queued` or `in_progress`. Its labels are those GitHub reports for the job. It is a case whether or not a runner is online.
- Decided: **label without runner**: a job of an active workflow on the default branch asks for a label set that no online runner of the repository (for an organisation, also of the organisation) carries in full, case ignored. With `group`, only the runners of that organisation group count; a group that cannot be read is the blind case. It needs no queued run.
- Decided: a label set is ours when it holds a label that does not start with `ubuntu-`, `windows-` or `macos-`. GitHub's own sets are never a case of the second kind.
- Decided: `runs-on` and job `if` are resolved for these forms only: literals and lists, `group`/`labels`, `vars.X`, `fromJSON(vars.X)`, `matrix.X` with a literal list, and `C && A || 'B'` where `C` is a conjunction. A conjunct `vars.X == 'v'` or `vars.X != ''` is evaluated with the repository and organisation variables; a `github.` conjunct counts as true. A false conjunct selects `B`; a job whose `if` is false is off. Anything else prints a line with the label `unknown`.
- Decided: one case per repository, workflow and label set. A waiting job and its workflow give one line, with the age.

## State and ownership

- `runner/waiting.rs` owns reading and judging. The command and the check call the same function, which takes the GitHub read as a parameter.
- The check keeps in its own data the cases of the last run. A signal is sent from the second run that sees a case; the inbox keeps it to one finding and clears it when the case ends.
- A repository that cannot be read makes the check blind and not complete, so no finding is cleared from missing data.

## Call paths

- E1. `main.rs` → `runner::run` → `waiting` verb in `runner/mod.rs` → `waiting::collect`.
- E2. `plangraph oversight run --check ci.waiting` → `ci_waiting::evaluate` → `waiting::collect`.
- Row in `checks.toml`: `id = "ci.waiting"`, `signal = "a CI job that no runner takes, seen twice"`, `algorithm = "threshold"`, `period = 3600`, `hosts = ["keeper"]`, `to = ["overseer"]`, `dedup = "ci.waiting:<subject>"`.

## Reuse

- `ci_watch::github::command` for `gh api`, `parse_inventory` rules for complete listings, `runner::queue::repository_slug`.
- `saphyr` for workflow files (already a dependency).
- The existing oversight timer and inbox; no new unit.

## Open points

- O1. Does an `unknown` line raise the exit code and a finding? Options: (a) it is printed and counted in a last line `unknown: N`, without exit 1 and without finding; (b) it is a case like the others. Default (a): a job output as a label, as in our queue canary, would otherwise alarm for ever.

## Tests

X1 to X4 and X6 are in `rust/plangraph-cli/src/runner/waiting_tests.rs`, X5 in `rust/plangraph-cli/src/oversight/checks/ci_waiting_tests.rs`, with stored GitHub answers. All fail today, because the modules do not exist.

- X1. E1, changed. cargo target plangraph-cli::runner::waiting_tests::a_queued_run_without_a_runner_is_one_line_and_exit_1. Asserts B1's line for the label `fleet-ci` at 90 minutes.
- X2. E1, changed. cargo target plangraph-cli::runner::waiting_tests::an_online_runner_and_a_short_queue_are_exit_0. Asserts B2's silence at 10 minutes.
- X3. E1, changed. cargo target plangraph-cli::runner::waiting_tests::a_switched_off_label_is_no_case_and_an_unresolved_one_is_unknown. Asserts B3's two results.
- X4. E1, changed. cargo target plangraph-cli::runner::waiting_tests::an_unreadable_answer_is_exit_2_with_the_repository. Asserts B4's exit and name.
- X5. E2, changed. cargo target plangraph-cli::oversight::checks::ci_waiting_tests::a_case_seen_twice_is_one_finding. Asserts B5's runs one, two and three.
- X6. E1, changed. cargo target plangraph-cli::runner::waiting_tests::an_idle_workflow_without_a_runner_in_its_group_is_one_line. Asserts B7's line with age `-` and exit 1, with no queued run and a matching label only on a runner outside the group.

## Non-goals

- Cancelling or rerunning runs, registering runners.
- A change of a workflow file or of the merge queue code.

## Acceptance

Command: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- waiting_tests oversight:: site::`; `oversight::` holds the existing test `checks_toml_matches_registry`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A job waiting 90 minutes for a missing label gives one line and exit 1. | X1 |
| B2 | E1 | An online runner and a short queue give exit 0. | X2 |
| B3 | E1 | A switched-off label gives nothing and an unresolved one says unknown. | X3 |
| B4 | E1 | An unreadable answer gives exit 2 and the repository. | X4 |
| B5 | E2 | A case gives one finding, from its second run. | X5 |
| B7 | E1 | An active workflow without a matching runner is reported before any run waits. | X6 |
| B6 | E1 | One live run over all owners ends with a result for every repository. | judged: needs the live computer and `[ci_waiting] owners` in its site file / exit 0 or 1, not 2 / output of `plangraph runner waiting`; private repository names stay out of the pull request text |
