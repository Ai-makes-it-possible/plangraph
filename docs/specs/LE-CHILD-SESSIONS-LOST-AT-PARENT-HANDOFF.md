# LE-CHILD-SESSIONS-LOST-AT-PARENT-HANDOFF

plan_source: Keeper digest, D-6381, D-6385, D-6389, D-6395, D-6488 and D-7300. Router rule 3.60 in router/DECISIONS.md:124 governs child carry. The landed baseline is ee58894dd.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 0e4a490acdf37d6aa92849ccdaf85d459f9ab057a5c4ccc817d51721131425b4

tree SHA-256: 46bd1768052889c2f1e8f529bc890b110ca4733d7bc74f0e294910b5777b0c3d

evidence_after_deploy: Exercise a parent recycle with a detached session, named service and spawner run. Attach registration, the refused incomplete card, the complete successor digest and the children’s continuing progress.

## Objective

Carry every live or unverified child to the parent role’s successor and surface children whose parent role is absent.

## Decision sources

- Rule 3.60 requires a durable child across parent generations. The digest records work lost with a fork and a background shell. Long work enters through fleet-launch with a parent, the spawner, or a detached named service; a foreground fork/subagent is permitted for work that completes before handoff.
- The Rust launcher already appends a role-keyed child index and sets the launch record's parent (`rust/pg-spawnd/src/session/storage.rs:209,255,301`). Preserve its old index as a migration input. The data checkout's legacy `router/bin/handoff-check::live_children` and `::check_children` already gather session/run children and carry unreadable hosts. Durable units, native lifecycle enforcement and consistent record ownership are the remaining scope.
- Identify a child by kind and immutable session name, service invocation identity or run ID. Parent ownership is the stable role. Match card entries by exact typed identifiers under In flight. Free text may describe purpose and next check.

## State and ownership

Fleet launch owns one durable record per full session name. A unit registration uses the manager’s invocation identity so an old terminal observation cannot discharge a newly started unit with the same name. Publish it before admitting launch success and retain the existing role record as the bootstrap pointer for restart (`rust/pg-spawnd/src/session/restart/lifecycle.rs::launch_spec`). Under the role lock, publish the parent's live-child projection from the authoritative records. Rebuild it from child records and the old append-only index after an interrupted publication. Spawner owner rows supply run status and recorded parent. A named service registration records parent role, host, unit identifier, invocation identity, worktree and status source before launch is acknowledged. Failed starts record a terminal outcome. Host or manager read failure leaves registered children carried as unknown. An explicit terminal observation releases a child from the live set. Dry runs write no child state.

## Call paths

Expose one inventory command that combines launch records, owner-backed spawner rows, registered services and active in-session tools. Use it for the handoff precheck, at successor cutover before retiring the predecessor, and for the native resume digest. Reject a missing active or unknown child, an active in-session fork/subagent, or unverifiable local turn state. Serialize admission and final validation by parent role and re-read inventory at cutover. On refusal preserve the current owner and ready marker. Detach long router close, waiver and grant passes as named services registered through the Rust command. The successor displays kind, ID, worktree, status source, bounded last line or unavailable status. The stall pass reports an orphan only after a complete observation establishes no live session for its parent role.

## Reuse

Use `storage::atomic_json`, `storage::role_lock`, `records_inventory::checked_runs`, `session::restart::lifecycle::row_is_live` and the existing resume renderer, with an inventory adapter for legacy records. Role messaging stays with the existing fleet inbox.

## Tests

- `successor_requires_all_detached_children_and_idle_forks` drives launch and successor commands through a session, service, spawner run, an unknown host and a running fork. Omitted children and active forks prevent retirement.
- `child_registration_survives_interrupted_parent_projection` restarts inventory with the per-session record committed and stale role projection, then checks duplicate-free recovery and one orphan alert after a verified parent loss.
- `carried_children_show_status_in_successor_digest` drives the native resume command and checks known and unavailable status rows for the same role across parent generations.

## Non-goals

Changes to spawner run execution, fleet message delivery and service scheduling policy are outside this item. New code and tests are Rust under D-7207.

## Acceptance

Run the card checks. Verify that the live successor receives the same child IDs and that each detached child's work continues across predecessor retirement.

Fold the shared launch and resume wiring into the same implementation batch as the context watchdog and role-aware Keeper work, or start it from their integrated head.
