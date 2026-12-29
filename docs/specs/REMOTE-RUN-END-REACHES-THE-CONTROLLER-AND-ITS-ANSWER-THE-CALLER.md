# REMOTE-RUN-END-REACHES-THE-CONTROLLER-AND-ITS-ANSWER-THE-CALLER

- plan_source. SHA-256 43ebd624f5edd7b3eccc7912b8be759c3e5b1fe73e4bb36c6f34059e21a19e71 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. ce4d5974abe47576cb624d1b08a772811ce67b9f3838585d25061ce8751263f6
- tree SHA-256. 38e4eb0161324459c7dfb2977d6c6c0c602fb5655f9a591ce60abddc321f2c8b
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

Trust the authenticated owner record generation, run ID and origin binding. Reuse polling state and checked-result transport. Within 60 seconds an open remote run gets a terminal revision or an explicit unavailable-owner result. Wait and session listing report that authoritative disposition and refuse stale running mirrors once the owner is unreadable. Accept `--parent-report RELATIVE_PATH` in Rust `pg-spawnd spawn` and `parent_report` on `plangraph_agent_spawn`. Bind the request to a local numbered session registered by `session/storage.rs::publish` under `Paths::session_spec`. Mint a per-launch capability in `session/launch_local.rs::local`, pass it to the launched session and store its verifier in the private registration once the runtime `session_id` is known. The local CLI reads the inherited capability. For MCP, pass it from the session's `pg-spawnd shim` in the initialize request's `_meta`, and verify it at `serve.rs` before accepting a report request. Match the registration's `session_name`, `session_id`, current `run_id` and local host to the capability. Ignore caller-supplied card or environment parent names as proof of identity. A missing, stale or mismatched binding refuses report mode before dispatch. Never forward the capability to the run owner or log it.

Use the registration's `cwd` field as the authority for the report root, with the fixed child directory `reports`. Resolve and open the registered `cwd/reports` at admission and pin its device and inode with the session and relative output path. Require an existing directory and normal relative components. Reopen and verify the same root and session generation on delivery. Walk directory descriptors without symlink following, refuse changed roots and traversal, and publish a new report atomically without replacing an unrelated existing file.

## State and ownership

The controller owns answer publication and delivery. After publishing the verified answer, append one addressed row to the existing fleet inbox used by `SessionInbox.deliver`. Derive the row's `turn` from run, attempt and the registered parent session ID. Under an exclusive flock on the private sibling `<role>.jsonl.lock`, scan complete rows for that turn and append one JSON line with `O_APPEND`, then sync before releasing the lock. Legacy `fleet_report.py::append_inbox` writes a whole line with `O_APPEND`. It neither uses this lock nor writes report-mode turns, so it can coexist without racing this dedupe. Never rewrite the inbox. The report-mode owner suppresses its legacy session notification while its other notifications continue.

Use the existing fleet hook entry point to deliver an addressed wake only to the runtime `session_id` pinned on that row. The inbox row records `queued_for_parent`. The verified caller acknowledges receipt through `pg-spawnd session report-ack TURN` after reading the report. The command verifies the same session capability, the turn and the published digest, and commits `delivered` in the controller record. Repeated acknowledgments return the same result. An append, role cursor or legacy `parent.delivered` marker alone cannot certify receipt. `pg-spawnd session report-pending` returns unacknowledged turns for that same verified caller if a hook exits before emitting its wake. Reuse a published report if identity and digest match. Terminal owner observation is independent of report delivery.

## Call paths

- E1. Extend `rust/pg-spawnd/src/run_owner_poll.rs::apply` and `settle_mirrors` for the owner view. Read it through `run_owner_wait.rs::wait` and `records_ps.rs::list`. The existing `result_owner.rs::load` accepts completed reviews only. Extend its owner-checked terminal artifact dispatch and the existing `checked_run_result.rs::publish` sealing boundary to admit read-only research answers requested at launch. Bind the artifact to the admitted owner, parent, run, generation and attempt, and check the terminal answer bytes and digest; keep the current review-specific scope and witness validation on review results. Save the acknowledgment in the controller’s durable run record through the existing owner reconciliation path. Carry the caller-bound reference from `cli.rs` and `tools.rs` (including the schema in `tools_list.json`) through `runs.rs::start_prepared`. Implement the inbox binding in `session/parent_report.rs`. Carry the report-mode marker through the native request in `spawn.rs::spawn`; the existing owner only seals the answer. Use `session/launch_local.rs`, `session/storage.rs`, `shim.rs` and `serve.rs` for session binding. Keep the existing fleet inbox location and row schema with additive report identity. Implement its addressed reader in `session/parent_report_inbox.rs` and route `tools/hooks/fleet_inject.py::run_hook` through that Rust port with a single forwarding line, preserving legacy role rows and cursor behavior. Use the same sibling lock around the Rust read and cursor update to prevent concurrent hooks from emitting the same turn. Update `main.rs` and the session dispatcher for the new spawn and report commands.

## Reuse

Reuse `run_owner_poll_tests.rs::daemon_polls_and_persists_an_owner_end`, the checked read-only result and the session inbox contract of `notify.py::SessionInbox.deliver` and `tools/hooks/fleet_report.py::append_inbox`. The Rust parent suite in `tests/fleet_launch/parent.rs` only pins parent identity. Round ingestion is telemetry, so the receipt lives with the controller’s existing run-owner reconciliation. Remove the manual remote-read procedure from the operations guide after end-to-end proof.

Map `rust/pg-spawnd/src/session/parent_report.rs` and `rust/pg-spawnd/src/session/parent_report_inbox.rs` and `tools/hooks/fleet_inject.py` to `docs/operations/spawner-run-queries.md` in separate fragments.

## Tests

- X1. E1, changed. cargo target pg-spawnd::run_lifecycle::remote_terminal_updates_wait_list_and_once_only_parent_delivery. Asserts B1's two hosts, terminal or explicit unavailable within a minute, wait and list agreeing, report containment, restart between inbox append and receipt save, one addressed wake through the installed hook entry point, and caller acknowledgment through the CLI after either launch request shape.
- X2. E1, changed. cargo target pg-spawnd::run_lifecycle::remote_delivery_refuses_a_changed_or_unsafe_report_target. Asserts B1's traversal, symlink, root replacement, forged parent name, stale capability, mismatched owner attempt and a successor with the same role. Assert one wake row across concurrent pollers and use report-pending after a lost hook response. Verify that only the original verified caller advances the delivery marker.

## Non-goals

Keep the existing controller owner mirror and one delivery path.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Publish the remote terminal record on the controller and deliver the checked answer to the initiating session once. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
