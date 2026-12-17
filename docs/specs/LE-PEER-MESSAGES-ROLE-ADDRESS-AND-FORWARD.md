# LE-PEER-MESSAGES-ROLE-ADDRESS-AND-FORWARD

plan_source: Accepted pipeline plan v1.1, U5 (§3). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main with U4 first in the shared PR, D-7251)

card SHA-256: 1102f86a6b6518ac7b48f6222d20d67a50a5c35c4203a46881f1e30553087ec7

tree SHA-256: c440c0661066fae4051d86da56fbd870d8f72d17274845045bb5b16483ab1ff4

evidence_after_deploy: Replay a synthetic authorized message and scoped write on each installed harness, including recipient ack and backend read-back, and attach the sanitized status matrix.

## Objective

Give supported agent harnesses one acknowledged front door for each authorized signed peer message, scoped Keeper mutation and scoped memory submission.

## Decision sources

- Accepted plan §2 D-j, §3 U5, U1 inventory rows 16–18 and 23–28 and MAP2 U5 define three front doors. Trusted launch state binds role, run/attempt, item/epoch, project and session ID with backend grants. The child supplies operation data and an idempotency ID. Keeper remains authoritative for grants and concurrency.
- Sign and submit messages with the shipped `fleet-msg` sender and its spool. `tools/fleet-msg` delegates send to `src/plangraph/fleet_bus/client.py`; the trusted Windows owner invokes that same installed module through its configured interpreter. Expose a narrow Linux session resolver from `rust/pg-spawnd/src/session/mod.rs` around the private `restart::lifecycle::in_role` (`session/mod.rs:15`, `lifecycle.rs:120`). The role owner publishes a v1 successor relation with host, role, exact old/new session IDs and counters and confirmation time under the existing role lock after verified predecessor exit. The bus registrar writes `fleet-session-recipients.json` in the trusted Plangraph config directory when it binds a live session. Each v1 JSON row contains canonical host, role, live session ID/counter, provisioned bus alias and registration generation. Keep the successor relation in the owner session state under the role lock. The relay verifies the host, unique live roster entry, binding generation and current healthy registered alias via `src/plangraph/fleet_bus/discovery.py:119`/Rust endpoint checks. Roster presence alone supplies no bus registration. Follow only verified successor relations ending at that registered session, and persist the original resolved recipient for stable send replay. Refuse missing, stale or ambiguous bindings.
- Under `message`, define `send` (target role/counter or exact session and body), `read` (the bound recipient's cursor and bounded page), and `ack` (exact message sequence read by the authenticated addressee). Use the existing bus sender, reads and `ack_message` via `rust/plangraph-cli/src/fleet_msg/endpoint.rs:267`. `src/plangraph/keeper/store_messages.py:254` permits the registered host to act for its addressee, so the relay must additionally prove the bound recipient session and sequence before spending its host grant. Sender, a different session on the same host, and a retired session cannot acknowledge. Keep sender accepted, recipient pending and recipient acknowledged as distinct states.
- Keeper heartbeat binds the current item, epoch and principal. For granted `apply_ops` edit requests bind the key and exact `base_seq`. Map request title to `title`, paired why/how to one `description` with the existing `Why:` and `How:` markers (`src/plangraph/keeper/brief.py:73`), and done to `done_criteria`. Require `criteria_reason` and `criteria_evidence` whenever criteria change, and include them alongside `done_criteria` in the edit `fields` object. `src/plangraph/keeper/store_input.py:97,112` extracts and validates these audit fields before applying the definition edit. `store_create.py:44,500` governs allowed fields and open/claimed state. Ordinary claimed edits refuse. A criteria-only claimed edit requires the existing router grant for that key. The relay never borrows a broader principal. Verify committed event plus item version. After an indeterminate apply, reconcile only against the original base and exact item event. Never silently retry with a new base.
- Check every memory envelope's project exactly equals the admitted project before write, including each completion-file line. `rust/og-memory/src/legs.rs:139,144` currently admits global and reduces success to a count. Route both paths through one scoped Rust writer helper using `rust/og-memory/src/io.rs::Memory::remember`. Return a per-envelope verified receipt with graph identity, project/kind/slug, request payload digest and commit receipt. Use existing scoped read-back and idempotence; an ambiguous prior write with differing current content needs existing receipt/state verification before any further mutation. Never replay a superseding write merely to recover a missing response. Surface conflict, outage, retained-blocked and partial publication under the existing status policy.

## State and ownership

One versioned request envelope holds the request ID, operation discriminant and payload on stdin. The relay binds authority from U4's per-attempt channel and trusted launch descriptor. Reuse the launcher's private Unix socket or local Windows pipe with peer/process membership and birth-identity checks. Carry only the locator through actual Unix and Windows run groups, the native writer command and ordinary CLI/MCP process wrapper. The backend authenticates in the parent. A tool subprocess inherits the locator but still requires membership of the admitted attempt; copying it to another run or changing an environment/project setting grants nothing. Close listeners and peers at finish, cancel, failed start and generation replacement. A non-tool profile gets no endpoint and explicit unavailability.

The owner persists a bounded journal keyed by run, attempt and request ID with payload digest, resolved recipient, backend identity and latest outcome. Replays with another payload conflict. Backend commit/delivery stores remain authoritative. Prior accepted, pending and unknown requests can reconcile at the same backend identity without reviving an old child endpoint. For scoped memory, journal by canonical envelope identity/digest within the admitted project as well, so submit-file recovery and interactive retry converge on the same already-verified receipt even across a replacement turn. Journal an uncertain result until read-back, including when a write changes the project head or a subsequent fact supersedes it. Retain journal state for normal run retention. A dry run performs shape/scope checks without writes or listeners.

## Call paths

Expose `plangraph agent-write message send|read|ack`, `plangraph agent-write keeper` and `plangraph agent-write memory`. Trusted tools use the configured adapter with a verified run principal. Native and ordinary tool-capable profiles use the U4 channel with the same typed operations. Extend `RunSpec` and the launch contract from U4 through `rust/worker-core/src/run/supervise.rs:57`, Unix and Windows group launchers (`group_windows.rs:82`), `rust/pg-spawnd/src/native_writer_session.rs:101`, and the ordinary wrapper reached from Python CLI/MCP. Bind a new channel on same-leg retry, cross-harness fallback or resume and close the old one before reuse. Only authorized parent/supervisor paths may publish their existing status for review or web; no child on those profiles can use this write relay. E03/E06–E08/E10–E13/E16/E18 are capability transport consumers; no approval/vote authority is added.

Implement U4 first in this PR. Route `memory_legs::inject`'s completion submission (`rust/pg-spawnd/src/memory_legs.rs:152,205`) and agent-write memory through the same scoped helper and replay policy. If the file path repeats a verified interactive envelope, include the same receipt and no extra backend mutation. Preserve the completion file and its durable recovery status. Other operator/global memory flows and U2/U3 completion transport keep their current contracts.

## Reuse

Reuse the shipped fleet-message sender protocol and spool, `fleet_msg::endpoint` reads and ack, existing live roster, host-authenticated bus registration, Keeper scoped transport and server-side `store_ops::apply_ops`. Reuse `Memory::remember` for conditional write, read-back and idempotence. Expose a narrow trusted scoped-submit entry point from `legs.rs` used for both U4's completion adapter and U5's interactive write. Start on main and implement U5 on the U4 commit inside the shared PR. If U4 is implemented on a separate unlanded head, start stacked on that pushed head under D-7251.

## Tests

- `stale_counter_delivery_requires_verified_successor_and_bus_binding` drives the public send operation through signed transport. Check stale-counter forwarding to the registered successor, refusal for unregistered/ambiguous targets or unverified predecessor exit, and stable recipient on journal replay across a later recycle.
- `agent_write_apply_ops_obeys_open_and_claimed_item_rules` drives the relay against real Keeper `apply_ops`, checks an open title/description and criteria edit with audit fields, stale base conflict, missing audit refusal, ordinary claimed refusal and a properly authorized claimed criteria-only edit.
- `every_tool_harness_reads_back_one_scoped_write_and_peer_ack` drives native and ordinary harness processes through Unix and Windows launch paths. Run public message read/ack as the addressee, attempt the same sequence from another session on its host, and test cross-run endpoint copying, tool subprocess access, finish/cancel closure, retry/fallback generations and dry-run.
- `scoped_memory_lost_receipt_reconciles_file_and_interactive_delivery` proves interactive success, response loss, completion-file duplicate and relay restart yield one backend fact and the same verified receipt. Exercise global/cross-project denial for both doors, stale generation and changed payload conflict.
- Extend `ready_starts_the_successor_from_the_snapshot_proves_it_and_stops_the_old_session` to assert the relation. Add `failed_predecessor_exit_leaves_no_successor_relation` to the same Linux library target. Keep the plangraph-cli library fleet-message suite passing.

## Non-goals

Keep workflow authority, completion notification, review outcome publication and the existing transport security under their current owners.

## Acceptance

Run the focused targets in the card, including the Linux pg-spawnd library session tests and the plangraph-cli library fleet-message suite. Attach the sanitized installed-harness receipt matrix with scope, read-back, signed send, recipient ack, known denials and retry recovery. Add source-to-doc mappings for the new Rust paths. Use `Gate-Edit: D-7247` for protected gate-path changes.

Ship with: LE-CODE-NAVIGATION-DONE-ITEMS-NEVER-REACHED-THE-WRITER-HOSTS
