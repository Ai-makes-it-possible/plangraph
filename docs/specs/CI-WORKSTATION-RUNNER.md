# CI-WORKSTATION-RUNNER

- plan_source. Supplied keeper digest for `plangraph:CI-WORKSTATION-RUNNER`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `c7e3604d0b4ba2a76d9f918bbb9f21ff78cdc369827d3630dc86879938571116`.
- tree SHA-256. `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy. D-7170 records successful workstation run 47436822433 and both runners online. Add a current read-only observation, including queued jobs or busy runners if present.

## Objective

Verify and close the already deployed second self-hosted runner for router-tests with current eligibility evidence.

## Decision sources

Router-data rule 3.68 (D-6582, D-6583 and D-6586) allows both Linux runners. D-7170 records enrollment and successful workstation run 47436822433 and authorizes a decision-based close. In the separate `Ch3fUlrich/plangraph-data` repository at `fd59ea8b8d8d`, `.github/workflows/router-tests.yml:20` selects the runner through `ROUTER_TESTS_RUNNER`. The card read set is local to this repository and the external workflow is pinned here.

## State and ownership

The existing runners, service and repository variable are owned by the host and repository admins. The closer owns a JSON snapshot with `repository`, `workflow_labels` parsed from the variable value, `job` with `name`, `run_id`, `runner_id` and `conclusion`, and `runners` from the full roster. Preserve each runner's numeric ID, status, boolean busy flag and labels as an array of label names. The historical job must identify an online workstation runner with `self-hosted`, `Linux`, `X64`, `workst`, and the roster must include another distinct online runner with matching workflow labels. Busy and available runners can both be online. On an incomplete readback retain D-7170 and report drift through the existing owner path.

## Call paths

Collect the raw evidence with these read-only commands before the keeper's decision-based close.

```sh
pg_router_repo='Ch3fUlrich/plangraph-data'
pg_router_run=47436822433
gh api --paginate "repos/$pg_router_repo/actions/runners?per_page=100"
gh api "repos/$pg_router_repo/actions/variables/ROUTER_TESTS_RUNNER"
gh api --paginate "repos/$pg_router_repo/actions/runs/$pg_router_run/jobs?filter=all&per_page=100"
```

Join the successful `router-tests` job by numeric runner ID. The card check evaluates the normalized readback and the raw responses remain attached to the evidence. Any re-enrollment after drift uses the existing approved host session and user service with restart on failure and linger.

## Reuse

Use the existing router-tests workflow and keeper decision close. D-7170 is the historical acceptance record.

## Tests

Run the evidence check with two distinct eligible online IDs, including a busy workstation and the successful job. Repeat with missing or nonboolean busy, wrong workstation labels, offline status, wrong job runner ID, and duplicate runner IDs. Each malformed or incomplete fixture must fail.

## Non-goals

A new runner installer, workflow edits, duplicate runner registration or a separate routing pool.

## Acceptance

Run the card check on the readback and close with decision reference D-7170 when the evidence is complete. A regression with usable historical evidence is a host finding.
