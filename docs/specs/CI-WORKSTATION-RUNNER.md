# CI-WORKSTATION-RUNNER

- plan_source. Supplied keeper digest for `plangraph:CI-WORKSTATION-RUNNER`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `bf31507b35b00a27634626d42877bf469660785b9eb16b7bb671a7c90366abc8`.
- tree SHA-256. `227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f`.
- evidence_after_deploy. D-7170 records successful workstation run 47436822433 and both runners online. Add a current read-only observation, including queued jobs or busy runners if present.

## Objective

Verify and close the already deployed second self-hosted runner for router-tests with current eligibility evidence.

## Decision sources

Router-data rule 3.68 (D-6582, D-6583 and D-6586) allows both Linux runners. D-7170 records enrollment and successful workstation run 47436822433 and authorizes a decision-based close. Router-data at `fd59ea8b8d8d`, `.github/workflows/router-tests.yml:15`, reads the JSON label variable for router-tests.

## State and ownership

The existing registered runner, service and repository variable are owned by the host and repository admins. The closer owns the evidence snapshot. Check that the workstation is a distinct eligible runner, online with the expected labels. A busy runner can be online. If the readback fails, retain D-7170 as historical evidence and report drift through the existing owner path.

## Call paths

Read the repository runner roster, label variable, and the jobs endpoint for the D-7170 run. Reconcile the workstation runner ID and successful job before the keeper's decision-based close. If an approved host session must re-enroll after drift, use the existing user service with restart on failure and linger. Use a short-lived registration credential through the approved host flow and keep it out of output.

## Reuse

Use the existing router-tests workflow and keeper decision close. D-7170 is the historical acceptance record.

## Tests

Compare the stored successful job and the current variable against two distinct eligible runner IDs. If live evidence is incomplete, the check remains incomplete.

## Non-goals

A new runner installer, workflow edits, duplicate runner registration or a separate routing pool.

## Acceptance

Run the card check on the readback and close with decision reference D-7170 when the evidence is complete. A regression with usable historical evidence is a host finding.
