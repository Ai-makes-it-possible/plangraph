# LE-PEER-MESSAGES-ROLE-ADDRESS-AND-FORWARD

plan_source: Accepted pipeline plan v1.1, U5 (§3). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: 7b77cfdfa27131f447447abd9d989b18565de5ae89a213978ca5670b4da0b060

tree SHA-256: 2cb35f74245b47e87b2da7e4fb8bd053dc762c649f007a88c7a9f6e33b0155fc

evidence_after_deploy: Replay a synthetic authorized message and scoped write on each installed harness, including recipient ack and backend read-back, and attach the sanitized status matrix.

## Objective

Give supported agent harnesses one acknowledged front door for each authorized signed peer message, scoped Keeper mutation and scoped memory submission.

## Decision sources

- Accepted plan §2 D-j, §3 U5, U1 inventory rows 16–18 and 23–28, MAP2 U5 and plan review r2 specify three authorized operations. The trusted launcher derives role, run ID and attempt, item and repository scope from the admitted card, record and live session registry. It supplies allowed verbs and destination role/session identity with each launch. The child supplies operation data and an idempotency ID. Keeper remains authoritative for mutation grants. Memory is limited to the configured project and supported memory kinds.
- Signed message uses the current `src/plangraph/fleet_bus/client.py::BusClient::send` as sender. It accepts a stable message ID and signs for the resolved identity using its canonical envelope, publishes to `src/plangraph/keeper/store_messages.py::post_message` and preserves its durable spool. The relay resolves target role through the admitted host's live roster and `rust/pg-spawnd/src/session/restart/lifecycle.rs::in_role`. For old counter addresses, extend `session/restart/successor.rs::run` to publish a scoped JSON relation with version, host, role, previous and current session IDs and counters, and confirmation time. Commit it under the existing role lock after confirming the new session and verified exit of the old one. Follow only a relation ending at the unique currently live session for that role. Ambiguous or absent targets refuse. Bind the resolved identity to the idempotency record so replay after session recycle cannot retarget the original message. Confirm delivery from the recipient's `ack_message` row, via `rust/plangraph-cli/src/fleet_msg/mod.rs` delivery reads. Wakes and sender receipts have distinct statuses.
- Keeper uses the existing scoped `heartbeat` request for the run's active item and claim epoch, with the backend idempotency header and authenticated lease/version read-back. Where the run's existing principal has a Keeper apply grant, allow item-definition `edit` ops for the bound key via `apply_ops`, with a required `base_seq` and permitted definition fields `title`, `why`, `how` and `done`. Read back the committed item version and event; `apply_ops` lacks HTTP idempotency support on main, so reconcile using the captured base sequence and exact item event. Never replay an indeterminate apply against a new base sequence. For ambiguous outcomes return `unknown` and preserve the request ID. The relay cannot borrow a broader principal. Approval, GO, ref change, merge, close, force and grant operations stay with existing owners outside this front door.
- Memory invokes `og-memory submit` over a validated envelope within the run's project. The existing conditional graph update and read-back supply the receipt. A conflict or retained-blocked memory submission reports its existing status and cannot fall back to another store.

## State and ownership

Use one versioned request envelope with request ID, operation discriminant and payload on stdin. The trusted adapter binds run, attempt and scope from the launch context. Do not accept client-chosen principal, endpoint or credentials. Direct trusted shell dispatch and relay return the same typed result (`refused`, `conflict`, `pending`, `committed`, `acknowledged`, `unknown`). The relay owns a private per-attempt request channel and a bounded request-to-receipt journal keyed by run, attempt and request ID, including payload digest, resolved recipient and backend receipt. Cap the channel request at 64 KiB and use the bus's stricter existing body cap for signed sends. Expire the request channel at attempt settlement and retain journal entries for the existing run retention period. A repeated ID with another payload conflicts. Unknown outcomes reconcile using the idempotency identity and backend read before retry. The bus spool, Keeper transaction and OgMemory remain the authoritative stores. Close channel access at finish/cancel and reject old generations. Dry-run validates shape and scope only. Refusal and failure release relay resources; retry uses the same durable identity.

## Call paths

Expose `plangraph agent-write message|keeper|memory`. Trusted tool shells can use the configured adapter directly. Native Codex and ordinary tool-capable Claude, OpenCode, agy, Qoder and Gemini profiles invoke the same command through a launcher-owned relay. Use an inherited private socket pair on Unix and an inherited private pipe pair on Windows. The launcher passes only the per-attempt endpoints into the admitted confinement. Close all other inherited handles and check the existing run identity on each request. Backend authentication stays inside the supervisor. Profiles without transport emit the unavailable capability in their brief. The supervisor uses the same adapters from Rust and binds actions to the verified process/run identity, never an ambient caller-supplied run ID. Isolated review and web profiles receive no generic mutation capability. Their existing trusted parent/supervisor may post authorized status through its own grant after checking run attribution. A child cannot author votes, approvals, or status for another run through that relay. The entry inventory's approval and seat-launch rules remain outside this change. Preserve U2/U3's result ownership and acknowledgements.

## Reuse

Call the existing fleet-message sender protocol through its shipped client and reuse Rust `fleet_msg::endpoint` identity/health checks and recipient ack. Reuse scoped authenticated Keeper transport and server-side `store_ops::apply_ops` concurrency checks, and use `rust/og-memory/src/legs.rs::submit` for validated writes. Report read-back from the authoritative backend; use the local journal only for request recovery. Use the existing launch and role resolution seams in `rust/pg-spawnd/src/runs.rs` and `native_writer_host.rs`. U4's read availability and U3's completion notification operate independently of this agent-initiated write contract.

## Tests

- `agent_write_routes_only_the_three_allowed_operations` drives the public CLI and trusted supervisor API with synthetic backends for all three operations. Assert signed message replay, Keeper epoch and lease read-back plus a granted edit at the expected item version, and verified memory receipt. Confirm backend refusal/conflict projection and authorization denies for grant, close, cross-project and forged principal requests.
- `every_tool_harness_reads_back_one_scoped_write_and_peer_ack` drives the production launch adapter with fake executables for installed tool profiles. A writer performs one scoped Keeper heartbeat or a scoped memory submission and one signed peer send, and the receiving profile explicitly acknowledges the same receipt. Exercise stale-session forward, ambiguous recipient refusal, dry-run, missing tool and isolated review/web without access to credentials, socket for another run or write verbs.
- `agent_write_lost_receipt_retry_is_idempotent` drops reply after backend commit, restarts the relay, replays the same ID and verifies a single backend write. Race stale generation, duplicate id with changed payload and receiver ack replay against the restored channel.

## Non-goals

Keep workflow authority, completion notification, review outcome publication and the existing transport security under their current owners.

## Acceptance

Run the focused Rust targets in the card and the existing `fleet_msg` unit suite. The lifecycle regression must prove both the accepted relation and its absence after an unverified predecessor exit. Attach the sanitized receipt table from a scoped relay replay, including both committed and recipient-acknowledged status.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS
