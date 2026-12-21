# CI-RUNNERS-HOSTED-AND-SELF-HOSTED-BALANCED

- plan_source. Supplied item `plangraph:CI-RUNNERS-HOSTED-AND-SELF-HOSTED-BALANCED`, owner words D-7358 and D-7360 (2026-12-21), relayed in the spec brief.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`.
- card SHA-256. `69f4464000c4dcd9f4057b24eba63565203baf84d9f4f1ab32510b2443faa4ce`.
- tree SHA-256. `d8fc271e1a77d7726a684db188a5b406259aebd24a4886384ca53d740a488e88`.
- evidence_after_deploy. Capture externally enforced admission readbacks, anonymous runner-role capacity checks and equivalent hosted/split cohorts. Report queue and run percentiles, workflow wall time, failures and the resulting routing decision.

## Objective

Choose hosted or eligible self-hosted Linux execution per CI job and measure its effect on delivery time without running fork code on a self-hosted runner.

## Decision sources

- D-7358 and D-7360 require mixed hosted and self-hosted execution, automatically selected per job. Use the two build-host Linux roles, including the workstation's WSL environment, before the controller role. Admit the controller last and only on fresh memory and keeper-health evidence. Configure machine identities outside the public tree.
- Every `pull_request` and manual dispatch stays hosted under this design. For `merge_group` or protected default-branch `push`, independently prove that the exact executed candidate contains no fork PR code. Check trusted service-side run provenance and full candidate membership, including every candidate PR in a merge group, and for push include every introduced change since the last verified boundary. A merge queue event, a main push, an approval or a workflow expression alone cannot establish this property. Unknown, mixed-origin or incomplete provenance stays hosted. Keep workflow limitations enforceable by the runner-access boundary outside PR-editable workflow code (`.github/workflows/tests.yml:5`, `.github/workflows/tests.yml:458`, `.github/workflows/tests.yml:1031`, `docs/ci-gate.md:100`).
- This item supersedes the manual self-hosted Linux and Windows trial-dispatch design in `tests.yml` specified by LAND-FREEZE-ON-RED-MAIN. The earlier branch trial requires four inputs and both Windows jobs, which cannot validate this new protected-event Linux pool. Keep the red-main and exact-revision gate and preserve the trial verifier for historical receipts. A manual dispatch of `tests.yml` uses hosted runners and cannot authorize the new pool or change runner variables. Validate the new policy through exact eligible protected-event canaries and external admission readbacks (`docs/specs/LAND-FREEZE-ON-RED-MAIN.md:18`, `docs/specs/LAND-FREEZE-ON-RED-MAIN.md:19`, `docs/specs/LAND-FREEZE-ON-RED-MAIN.md:20`).
- **Q1. Which trusted admission control can this repository enforce?** Options are an externally restricted runner group and a protected workflow plus exact-job single-use admission, or equivalent external isolation that proves those same constraints. Default to the first once an admin verifies repository and plan capability. Keep public CI hosted wherever the external control cannot be proven. Repository-wide labels and approval-only gating do not qualify.
- **Q2. Which jobs and memory floor start the trial?** Options are a limited retryable Linux suite subset or all eligible Linux jobs with equivalent resource controls. Default to a bounded Rust canary on the two build roles, then expand by measured job class. For the controller, choose either a keeper reserve plus per-job peak and safety margin or a dedicated hard-capped runner allocation with equivalent spare capacity. Default to the measured reserve policy. The operator supplies numeric thresholds, measurement freshness and job caps before enabling the controller.
- **Q3. What earns continued split routing?** Options are a fixed matched-cohort rule or an owner-approved threshold with a time budget. Default to matching event, job class, suite selection and cache regime, then requiring lower workflow wall-time p50, non-regressing p95 and no failure-rate regression. Set minimum sample size and observation window before enrolling the trial. Inconclusive cohorts retain the hosted setting for that class.
- **Q4. Does the old variable workflow need a replacement trial lane?** Options are to retire its operational use in this public workflow or seek separate owner approval for an isolated, access-restricted branch trial that cannot admit public workflow jobs. Default to retiring live use here and keeping historical receipts readable.

## State and ownership

A trusted dispatcher reads approved host capacity, job class and GitHub provenance. It grants a short-lived single-job reservation only for the exact admitted run/attempt/job under a verified workflow revision. Fresh isolated Linux environments must lack keeper access and access to other runner or workstation state. Enforce controller capacity atomically against outstanding grants. Stale, busy, offline or insufficient hosts lose eligibility. Release on completion, cancellation, launch failure and expiry. Fall back to hosted if capacity or authority is absent before scheduling self-hosted, and preserve a bounded recovery for a lost runner so the required gate cannot wait indefinitely. Never reuse an assignment for a different run or candidate. Apply the event/provenance contract to every self-hosted label and retire contradictory Windows opt-ins from this workflow (`.github/workflows/tests.yml:1421`, `.github/workflows/tests.yml:1493`, `.github/workflows/tests.yml:1750`, `docs/operations/ci-runners.md:5`).

CI Watch owns attempt-keyed metrics collected from trusted Actions job data. Record workflow/event, job and matrix class, run/attempt/job identity, runner kind and result. Calculate queue wait from the job becoming queued to start, and runtime from start to completion. Treat missing timestamps and skipped/cancelled attempts explicitly. If the jobs endpoint lacks a per-job queued timestamp, use a trusted queued event or record queue wait unknown. Keep hosted and self-hosted distributions and workflow wall time as separate measures. Retain samples across reruns and deduplicate repeated observations (`rust/plangraph-cli/src/ci_watch/github.rs::Github`, `rust/plangraph-cli/src/ci_watch/timing/mod.rs::observe`, `docs/ci-gate.md:252`).

## Call paths

- E1. Runner admission and CI Watch ingestion.

Keep `select` and the final `ci-gate` hosted. The trusted selector and runner-access boundary share a per-job admission result; eligible Linux jobs adopt that result at scheduling and use it for cache/target handling. Preserve existing job names, suite selection, required gate behavior and exact-revision evidence. CI Watch reads same-attempt job rows and produces the cohort comparison. Treat host enrollment and repository settings as explicit deployment actions. The implementation workflow edit is planned in this card (`.github/workflows/tests.yml:34`, `.github/workflows/tests.yml:1750`, `docs/ci-gate.md:100`).

## Reuse

Use `plangraph runner` isolation, setup and check, the data-runner item's verified roster and job readback method, and CI Watch jobs/timing collection. The data-runner proof establishes operational capacity. Verify admission and workload isolation for the public repository separately (`docs/operations/ci-runners.md:5`, `docs/specs/CI-WORKSTATION-RUNNER.md`).

RIN-LEDGER-ARCHIVE-FLIP owns the generated docs-map fragments for this batch and the shared edits to `docs/keeper-operations.md`. Include the mapped documentation and the implementation changes it covers in the same checked landing range. See the scope table in the archive spec.

## Tests

- X1. E1, changed. cargo target ci_runner_balance::public_events_and_fork_lineage_never_admit_self_hosted. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/ci_runner_balance.rs` (new). Exercises runner admission and workflow contract fixtures for fork and same-repo PRs, dispatch, mixed merge group, main push including fork changes and unproven ancestry. Assert refusal even with self-hosted variables enabled and verify a proven safe candidate is eligible. Include an old four-input dispatch fixture. It remains hosted and cannot mint a receipt authorizing the new pool. Verify the historical verifier still rejects a legacy trial receipt missing either required Windows result. The base has event expressions without full candidate proof.
- X2. E1, changed. cargo target ci_runner_balance::runner_fallback_respects_controller_reserve. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/ci_runner_balance.rs` (new). Exercises slot choice across both build hosts, stale/offline capacity, concurrent grants, controller memory floor, cancellation and expiry. Ensure untouched hosted gate behavior.
- X3. E1, changed. cargo target ci_runner_balance::timing_compares_attempts_and_runner_kinds. Asserts B1's expected result. Fixture `rust/plangraph-cli/tests/ci_runner_balance.rs` (new). Drives CI Watch ingestion with retries, partial timestamps, matrix rows and differing suite classes. Prove the selected decision can distinguish a faster runtime from slower end-to-end delivery.


## Non-goals

Self-hosted pull-request execution, changes to required-check identity or coverage, replacing the data repository runner, and public publication of host inventory.

## Acceptance

| ID | Entry point | Observable result | Checks |
| --- | --- | --- | --- |
| B1 | E1 | Protected runner admission excludes fork lineage, respects capacity and measures cohort outcomes. | X1 X2 X3 |

Run the card check. Require the deployment evidence before enabling the split. Verify that a trusted merge-group or push can use both kinds, fork lineage stays hosted, and telemetry yields a recorded routing decision for each trial class.
