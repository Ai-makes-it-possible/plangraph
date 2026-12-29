# REMOTE-RUN-END-REACHES-THE-CONTROLLER-AND-ITS-ANSWER-THE-CALLER

- plan_source. SHA-256 43ebd624f5edd7b3eccc7912b8be759c3e5b1fe73e4bb36c6f34059e21a19e71 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. fa1972d4e0632ba673d424a88e964e27f68d65a9258d643ad5e05fc7a25fce06
- tree SHA-256. ae8a07e27dcc8f6726a61fde220a4e960edb73093dfdf22bde9db313cf50d61f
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

Trust the authenticated owner record generation, run ID and origin binding. Reuse polling state and checked-result transport. Within 60 seconds an open remote run gets a terminal revision or an explicit unavailable-owner result. Wait and session listing report that authoritative disposition and refuse stale running mirrors once the owner is unreadable. Accept the optional `--parent-report RELATIVE_PATH` on a new Rust `pg-spawnd spawn` CLI path using the same request dispatch as MCP and `parent_report` on the `plangraph_agent_spawn` MCP tool with its existing parent identity. Resolve the report root from the authenticated initiating session’s controller-side registration. Pin the parent, root identity and relative output path together at admission and reject a report request without a verified parent. Allow only a path contained within the caller's designated report directory and reject symlinks or traversal at creation time.

## State and ownership

The controller owns answer publication and the delivery receipt. Atomically publish a verified answer, then deliver to the same filesystem session inbox used by `src/plangraph/spawner/notify.py::SessionInbox.deliver`, with a stable run-attempt-and-parent turn ID. The Rust binding locks the existing inbox, verifies whether that turn ID already exists, and appends and durably syncs the existing inbox row shape only if absent. Verify the antecedent report digest and inbox row before marking `delivered`; retries and controller restarts use the same turn ID. In report mode the run owner leaves session notification to the controller, while its other notifications continue. Do not emit a competing legacy session wake for that turn. Persist a retryable pending state across read, write or wake failure. Reuse a published file if identity/digest match. Legacy `parent.delivered` alone cannot certify this delivery. End-of-run polling needs no parent and records terminal status even when answer delivery is pending.

## Call paths

- E1. Extend `rust/pg-spawnd/src/run_owner_poll.rs::apply` and `settle_mirrors` for the owner view. Read it through `run_owner_wait.rs::wait` and `records_ps.rs::list`. The existing `result_owner.rs::load` accepts completed reviews only. Extend its owner-checked terminal artifact dispatch and the existing `checked_run_result.rs::publish` sealing boundary to admit read-only research answers requested at launch. Bind the artifact to the admitted owner, parent, run, generation and attempt, and check the terminal answer bytes and digest; keep the current review-specific scope and witness validation on review results. Save the acknowledgment in the controller’s durable run record through the existing owner reconciliation path. Carry the caller-bound reference from `cli.rs` and `tools.rs` (including the schema in `tools_list.json`) through `runs.rs::start_prepared`. Implement the inbox binding in `session/parent_report.rs`. Carry the report-mode marker through the native request in `spawn.rs::spawn`; the existing owner only seals the answer. The controller owns the inbox append and report file. Port the one `SessionInbox` append boundary to native code for report-mode launches under the freeze, sharing the same inbox locking and on-disk receipt contract.

## Reuse

Reuse `run_owner_poll_tests.rs::daemon_polls_and_persists_an_owner_end`, the checked read-only result and the session inbox contract of `notify.py::SessionInbox.deliver` and `tools/hooks/fleet_report.py::append_inbox`. The Rust parent suite in `tests/fleet_launch/parent.rs` only pins parent identity. Round ingestion is telemetry, so the receipt lives with the controller’s existing run-owner reconciliation. Remove the manual remote-read procedure from the operations guide after end-to-end proof.

Register the source mapping `rust/pg-spawnd/src/session/parent_report.rs` to `docs/operations/spawner-run-queries.md` in its own fragment.

## Tests

- X1. E1, changed. cargo target pg-spawnd::run_lifecycle::remote_terminal_updates_wait_list_and_once_only_parent_delivery. Asserts B1's two hosts, terminal or explicit unavailable within a minute, wait and list agreeing, report containment, restart between inbox append and receipt save, and one accepted inbox turn through the CLI and MCP request shapes.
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
