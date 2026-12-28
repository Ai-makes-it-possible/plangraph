# REMOTE-RUN-END-REACHES-THE-CONTROLLER-AND-ITS-ANSWER-THE-CALLER

- plan_source. SHA-256 43ebd624f5edd7b3eccc7912b8be759c3e5b1fe73e4bb36c6f34059e21a19e71 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. d257588ac21cf7dc557171e745c68b7ad2bcca65140221c95f15c2f00787ea88
- tree SHA-256. 9db8387e665dc554f1b412edd74185b5f5a60c0effb07b2d4fe2afead287e0f9
- evidence_after_deploy. Run one remote research job and record end time, controller import, checked answer file and one caller wake acknowledgment.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Publish the remote terminal record on the controller and deliver the checked answer to the initiating session once.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. The run owner publishes a terminal record. The controller reconciles it and delivers its checked answer.

Takes in. Owner disposition, result and pinned parent report destination.

Gives. Fresh wait/list status and one acknowledged wake.

Replaces. Manual lookup of remote terminal records and answers.

## Decision sources

Source summary. B1 and repeated December 26 reports. Owner polling exists on main, with parent answer handoff still required.

Trust the authenticated owner record generation, run ID and origin binding. Reuse polling state and checked-result transport. Within 60 seconds an open remote run gets a terminal revision or an explicit unavailable-owner result. Wait and session listing report that authoritative disposition and refuse stale running mirrors once the owner is unreadable. Pin the recipient and relative output path at admission. Allow only a path contained within the caller's designated report directory and reject symlinks or traversal at creation time.

## State and ownership

The controller owns answer publication and the delivery receipt. Atomically publish a verified answer, then deliver via the existing parent handoff with a run-and-parent idempotency key, then mark `delivered` after acceptance. Persist a retryable pending state across read, write or wake failure. Reuse a published file if identity/digest match. Legacy `parent.delivered` alone cannot certify this delivery. End-of-run polling needs no parent and records terminal status even when answer delivery is pending.

## Call paths

- E1. Extend `rust/pg-spawnd/src/run_owner_poll.rs::apply` and `settle_mirrors` for the owner view. Read it through `run_owner_wait.rs::wait` and `records_ps.rs::list`. Fetch bytes through `result_owner.rs::load` and project the acknowledged event through `session/round_cli.rs::ingest_native_runs`. Add the caller-bound report reference at `runs.rs::start_prepared` and consume it on controller reconciliation.

## Reuse

Reuse `run_owner_poll_tests.rs::daemon_polls_and_persists_an_owner_end`, the checked read-only result and the parent receipt contract in `docs/specs/NATIVE-LAUNCH-PARENT-HANDOFF.md`. Reconcile via that path and use the parent suite in `rust/pg-spawnd/tests/fleet_launch/parent.rs` as the fixture model. Remove the manual remote-read procedure from the operations guide after end-to-end proof.

## Tests

- X1. E1, changed. cargo target pg-spawnd::run_lifecycle::remote_terminal_updates_wait_list_and_once_only_parent_delivery. Asserts B1's two hosts, terminal or explicit unavailable within a minute, wait and list agreeing, report containment, restart retries and one acknowledged wake.
- X2. E1, changed. cargo target pg-spawnd::run_lifecycle::remote_delivery_refuses_a_changed_or_unsafe_report_target. Asserts B1's traversal, symlink, mismatched owner attempt and acknowledgment loss without premature delivered marker.

## Non-goals

Keep the existing controller owner mirror and one delivery path.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Publish the remote terminal record on the controller and deliver the checked answer to the initiating session once. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
