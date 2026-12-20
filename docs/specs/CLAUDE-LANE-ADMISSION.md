# CLAUDE-LANE-ADMISSION

- plan_source. Supplied keeper digest for `plangraph:CLAUDE-LANE-ADMISSION`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `65d1b9b0001e2f0e0d4c2f3b6954306045d70c7ddd1ae526dd110d37e482d045`.
- tree SHA-256. `a0a3a2ff732c327e0c6bc8e2b6acef7a25b3c7554427b389dc259b45dac688f4`.
- evidence_after_deploy. Record one controlled same-key concurrent launch with a single admitted run, plus a dry run followed by one real launch for the same key.

## Objective

Serialize Claude writer admission and run registration against the authoritative spawner state while keeping dry runs read-only.

## Decision sources

D-6826, router rule 3.35 and the November 25 router-data handover's `replans/pr5-replan.json` slice 8 supply the complete design. Keep dependency edges LANE-GUARD-MCP-DISPATCH and CLAUDE-TYPED-BATCH-INPUT-BASE. At the pinned base, typed admission is in `rust/pg-spawnd/src/session/external_run.rs::fresh_prompt_with`, and `rust/pg-spawnd/src/lane_launch.rs::admit_launch` only checks state. The second check in `rust/pg-spawnd/src/session/mod.rs::local` runs before registration and leaves a race. The prior review found that locking the routing directory while scanning the spawner directory leaves both launches able to pass. Use the one spawner state path for all three operations.

## State and ownership

Resolve state once at target `local` entry using `crate::state::resolve_state`. Add an explicit check-only or reserve mode to the shared admission entry while preserving the existing check-only caller contract. For reserve mode, take a bounded exclusive lock on the canonical state directory's admission lock, check live runs, matching Keeper lanes and active reservations, then reserve all canonical item keys with one random owner identity. A reservation stores keys, process-start identity, time and an expiry for abandoned pre-registration work. Live owners with an expired clock stay held until their identity is disproved. Recover stale reservations under the same lock using the run lifecycle's process identity semantics. Reserve immediately before registration, after slow setup. Reacquire and verify the same owner identity when publishing the run record with admitted item keys. Publish first, remove the reservation second. A crash between those operations leaves a live durable record, so recovery can safely retire its matching reservation. If registration fails before publication, drop only that attempt's reservation. If a command fails after publication, mark the run terminal through the lifecycle. Check-only reads the existing directory without creating a lock file or changing records. A racing check is advisory and the subsequent reserve reevaluates admission.

## Call paths

Route fresh typed or plain item-bearing Claude writer launches through `lane_guard::admit_launch`, which delegates to the shared admission logic. Keep prompt composition and typed base pinning before admission. Target invocation owns the decision, including forwarded launches from `session/remote.rs`. Map `lane_collision` and `lane_unreadable` to exit 2 with the holding lane or reason. Accept a nonblank single-line override from typed input or `--lane-override`. If both are supplied require equality. An override can authorize a Keeper-side lane only. A local live run, reservation or unreadable state remains authoritative. Persist the reason when used. Restore a verified original record for restart and retain its keys and base. Ordinary non-writer sessions and unkeyed legacy operator sessions retain their existing lifecycle behavior.

## Reuse

Reuse `lane_guard::launch_keys`, `lane_guard::scan_runs`, `lane_keeper::admit`, `pg_worker_core::lockfile` and `external_run::Registered`. Keep the existing typed rendering and role-normalization paths. If the dependency has already introduced a reservation owner, extend that implementation.

## Tests

Use separate routing and spawner directories and a barrier in `claude_two_concurrent_launches_of_one_key_admit_one`. Require one registered run and one refusal. `claude_dry_run_leaves_no_reservation` verifies no durable changes and then launches once. `claude_refusal_names_the_holding_lane`, `claude_override_reason_lands_in_the_record` and `claude_restart_is_not_admitted_against_itself` retain the old design coverage. Exercise a registration error, a lost acknowledgement after publish, a stale crashed reservation and a forwarded dry run.

## Non-goals

Changing which roles may run Claude, fleet route order, or converting the legacy Python spawner.

## Acceptance

Run the card check and confirm the five named cases executed. A contender arriving at every boundary must see either the reservation or the admitted run. The pre-registration failure fixture must leave the item launchable again.
