# CI-GATE-CANCELLED-RUN-IS-NOT-COMPLETED

- plan_source. B2 work brief and repository evidence for `plangraph:CI-GATE-CANCELLED-RUN-IS-NOT-COMPLETED`.
- base commit. `08bbad8e9dde3b62bd513b1275136e465722ac7e`.
- card SHA-256. `6dccb6f510c0b4d81d54c18b7791ea894cf3fa7c263b180c6cdccc5bca0541d9`.
- tree SHA-256. `bd810e1df080d2cbab2bb8e72d53f26b7484920015e3a47ed76d31dded77b541`.
- evidence_after_deploy. Retain the first hosted or installed-hook result that exercises the corrected path.

## Objective

An abandoned Actions attempt must leave a new full PR run free to establish its own gate verdict (`rust/plangraph-cli/src/ci_select/gate.rs::problems`).

## Decision sources

- The existing bot-authored `train-ci` status binds the exact merge, PR number, run and attempt. A status alone cannot distinguish a failure from an interrupted workflow (`rust/plangraph-cli/src/ci_select/evidence.rs::duplicate`, `.github/workflows/tests.yml:1939`).
- Use the Tests workflow's Actions run records for the same PR head. Accept the newest matching earlier receipt only when the current attempt number agrees, its status is completed, and its conclusion matches `success` or `failure`. A cancelled, pending, superseded or unavailable attempt supplies no duplicate result. Keep the genuine failure verdict (`rust/plangraph-cli/src/ci_select/gate.rs::problems`).

## State and ownership

The selector consumes the status and Actions listing from the current job. The workflow passes both files only when both API requests succeed. If the runs request fails after the statuses request succeeds, neither file supplies reuse evidence. An eligible full PR therefore schedules its full suite, even when the discarded statuses contain an earlier failure. The job owns the read-only API calls and strips its token before Cargo (`.github/workflows/tests.yml:162`, `rust/plangraph-cli/src/ci_select/command.rs::select`).

## Call paths

Pass the Actions JSON to `plangraph ci select` where the opened and labelled PR events pass the status file. The existing gate and suite job conditions consume `duplicate` as before (`.github/workflows/tests.yml:49`, `rust/plangraph-cli/src/ci_select/command.rs::select`).

## Reuse

Extend `evidence::duplicate` and preserve the existing status description and gate output format. Keep API handling in the workflow selector invocation and all receipt decisions in Rust.

## Tests

`full_pr_duplicate_requires_current_terminal_attempt` drives the actual selector and gate steps for a cancelled predecessor, a genuinely failed predecessor, a superseded attempt and a failed runs lookup after a successful statuses lookup. The failed lookup must leave `duplicate` unset, select full coverage and allow the gate to use the new job results. The cancelled and superseded cases fail at the original base because the legacy selector skipped the new suites. The genuine failure is a control. `ci_select_landing_and_duplicate_evidence` covers matching success and missing run metadata.

## Non-goals

Keep dispatch proof and landing authorization independent (`rust/plangraph-cli/src/ci_select/dispatch.rs::reusable`, `rust/plangraph-cli/src/ci_select/evidence.rs::landing`).

## Acceptance

`cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test ci_workflow_rules full_pr_duplicate_requires_current_terminal_attempt` exits zero and runs the named regression.
