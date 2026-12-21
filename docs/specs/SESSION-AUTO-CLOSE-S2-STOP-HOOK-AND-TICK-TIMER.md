# SESSION-AUTO-CLOSE-S2-STOP-HOOK-AND-TICK-TIMER

- plan_source. Supplied keeper item plangraph:SESSION-AUTO-CLOSE-S2-STOP-HOOK-AND-TICK-TIMER, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 4e257ce1494f326357318d90c85414707249af60450b7f9bb43f8e7c0d0a0c41
- tree SHA-256. 950991d5c9c60d6b7d6b1b2243a4d9e3bcc9d33fd9b66c8d418aa8c06228250a
- evidence_after_deploy. Required. Collect the paired stop and resume log lines and acknowledgement during the authorized canary.

## Objective

Activate the workstation timer and Claude Stop hook with paired lifecycle evidence.

## Decision sources

D-6826 and D-6846 require a routing D-id for the persistent timer and an operator permission decision for the hook. The supplied dependencies include S1, S3, S4, S5, SESSION-CLOSE-SYSTEMD-TICK-TEST and the landed unknown-sidecar fix. docs/SESSION-LIFECYCLE.md:102 describes the staged state.

## State and ownership

The workstation user manager owns the enabled timer. The operator owns Claude settings. Save the prior timer state and Stop registration so rollback can restore them without disturbing unrelated hooks. The lifecycle tool owns the logs.

## Call paths

- E1. Verify the deployed binary and units, then enable pg-session-resume.timer and register the existing stop-hook for the Claude Stop event using the operator-approved settings layer. Start one managed canary, await DONE stop, deliver exact-head findings and capture resume and acknowledgement. Roll back the enablement if the canary fails.

## Reuse

Use deploy/systemd/pg-session-resume.service, deploy/systemd/pg-session-resume.timer and rust/pg-session-resume/src/main.rs::stop_hook. No tracked unit edit is required by the batch contract.

Wait for the systemd fixture before editing the handoff runbook. Its unskipped witness then feeds this activation. The parent evidence index follows this slice.

## Tests

The card checks the versioned result available to the worker. Closing the item also requires the operational evidence below.

## Non-goals

Keep live workstation paths and permissions outside the repository. Keep unit implementation with the systemd test slice.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Write the exact checkpoint lines '### Workstation timer and Stop hook activation' and 'Deployment evidence: matching stop, resume and resume-acked' in docs/SESSION-LIFECYCLE.md. Include the procedure, permissions, rollback, log capture and same-handle correlation. The card command checks those tracked runbook anchors without a user manager. | judged: worker check is offline / both required runbook lines are present / card check exit and the reviewed runbook |
| B2 | E1 | After activation, the workstation owner verifies systemctl --user is-enabled pg-session-resume.timer and systemctl --user is-active pg-session-resume.timer. The same canary logs one event=stop reason=done and one event=resume reason=findings for the same handle and event=resume-acked for that round. Attach the log lines and command exits to the deployment evidence. | judged: the workstation needs authorization and a user manager / the timer checks pass and paired log evidence refers to one handle and round / signed workstation evidence |

Run the card’s check command: `rg -Fx '### Workstation timer and Stop hook activation' docs/SESSION-LIFECYCLE.md && rg -Fx 'Deployment evidence: matching stop, resume and resume-acked' docs/SESSION-LIFECYCLE.md`.

## Open questions

- Q1. Enablement authority? A (default) Wait for the routing D-id and a separate operator authorization for the Claude settings change. B Use one relayed operator ruling with a D-id that explicitly covers both operations.
