# SESSION-AUTO-CLOSE-S2-STOP-HOOK-AND-TICK-TIMER

- plan_source — Supplied keeper item `plangraph:SESSION-AUTO-CLOSE-S2-STOP-HOOK-AND-TICK-TIMER`, batch sb13-1102, 2026-12-21 12.33 UTC.
- base commit — `38e38aaee`.
- card SHA-256 — `8ff02392bb9634b4cfbb59c94a3ac5d438c273113e8305002b2cde6f131393ae`.
- tree SHA-256 — `08a45baef0e19b0734d5f479ae5b44f3e25c61210ad3f6d9c7db02c5515acb62`.
- evidence_after_deploy — Required. Collect the paired stop and resume log lines and acknowledgement during the authorized canary.

## Objective

Activate the workstation timer and Claude Stop hook with paired lifecycle evidence.

## Decision sources

D-6826 and D-6846 require a routing D-id for the persistent timer and an operator permission decision for the hook. The supplied dependencies include S1, S3, S4, S5, SESSION-CLOSE-SYSTEMD-TICK-TEST and the landed unknown-sidecar fix. docs/SESSION-LIFECYCLE.md:102 describes the staged state.

## State and ownership

The workstation user manager owns the enabled timer. The operator owns Claude settings. Save the prior timer state and Stop registration so rollback can restore them without disturbing unrelated hooks. The lifecycle tool owns the logs.

## Call paths

E1. Verify the deployed binary and units, then enable pg-session-resume.timer and register the existing stop-hook for the Claude Stop event using the operator-approved settings layer. Start one managed canary, await DONE stop, deliver exact-head findings and capture resume and acknowledgement. Roll back the enablement if the canary fails.

## Reuse

Use deploy/systemd/pg-session-resume.service, deploy/systemd/pg-session-resume.timer and rust/pg-session-resume/src/main.rs::stop_hook. No tracked unit edit is required by the batch contract.

## Tests

Acceptance uses the existing checks and the recorded operational evidence below.

## Non-goals

Keep live workstation paths and permissions outside the repository. Keep unit implementation with the systemd test slice.

## Acceptance

B1. The workstation log contains exactly one event=stop reason=done and one event=resume reason=findings for the same handle plus event=resume-acked. The runbook records the approved configuration, test revision, time window and rollback outcome if exercised.

Run `systemctl --user is-enabled pg-session-resume.timer && systemctl --user is-active pg-session-resume.timer`.

## Open questions

- Q1. Enablement authority? A (default) Wait for the routing D-id and a separate operator authorization for the Claude settings change. B Use one relayed operator ruling with a D-id that explicitly covers both operations.
