# CLAUDE-LANE-ADMISSION

- plan_source. Supplied keeper digest for `plangraph:CLAUDE-LANE-ADMISSION`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `8433aaa3ddf84acda6df4029ad4fda6bfa714a0a27932927e084d123a1c89bd9`.
- tree SHA-256. `a0a3a2ff732c327e0c6bc8e2b6acef7a25b3c7554427b389dc259b45dac688f4`.
- evidence_after_deploy. Record one controlled same-key concurrent launch with a single admitted run, plus a dry run followed by one real launch for the same key.

## Objective

Serialize Claude writer admission and run registration against the authoritative spawner state while keeping dry runs read-only.

## Decision sources

D-6826, router rule 3.35 and the November 25 router-data handover's `replans/pr5-replan.json` slice 8 supply the design. Keep dependency edges LANE-GUARD-MCP-DISPATCH and CLAUDE-TYPED-BATCH-INPUT-BASE. At the pinned base, `rust/pg-spawnd/src/session/external_run.rs::fresh_prompt_with` reaches the repository-aware Keeper callback through `lane_launch.rs::check_writer_lanes`. The narrower `admit_launch` only checks state. The second check in `session/mod.rs::local` runs before registration and leaves a race. Use the single spawner state path for checks, reservation and registration.

## State and ownership

Resolve state once at target `local` entry using `crate::state::resolve_state`. Extend the shared `check_writer_lanes` implementation with a companion `reserve_writer_lanes` that accepts the same state, repository, keys, override reason and Keeper callback and returns the applied override plus an owned reservation. Preserve the existing check-only signature and behavior of callers in `lane_admit.rs`. Check-only observes reservations without creating a file, pruning or taking the exclusive lock. Reserve reevaluates live runs, reservations and the Keeper result under the exclusive lock.

Use `pg_worker_core::lockfile::lock_for` with a 5-second acquisition budget on `<state>/lane-admission/reservations.lock` at reserve, register and cleanup. Publish one private atomic JSON file `<state>/lane-admission/reservations/<owner_id>.json` for the entire set of keys. The schema is `{schema: 1, owner_id, item_keys, process_identity, created_at, expires_at, run_id}`. Use a random lowercase UUID for `owner_id`, the lifecycle PID/start identity, Unix seconds and a 120-second expiry. Bind the reserved run ID before publication and include the owner ID in that run's durable record. Cleanup after expiry requires confirmed dead or replaced process identity and no matching published run. Live or unknown owners remain held. When a matching run exists, retire the reservation under lock and let the run own the keys. Malformed state or lock timeout maps to `lane_unreadable`, with no partial reservation.

Reserve after slow launch preparation. Under the registration lock, verify reservation ownership and atomically store the durable run before removing its reservation. A pre-publication failure releases exactly its own keys. A failure after publication marks the run terminal through the lifecycle. Recovery handles a crash between publication and reservation cleanup, without freeing the keys while the run is live.

## Call paths

Extract keys for fresh typed or plain item-bearing Claude writers and use `lane_launch::reserve_writer_lanes` for launch or `lane_launch::check_writer_lanes` for dry run. Use `lane_keeper::admit` for both. Keep prompt composition and typed base pinning before admission. Target invocation owns the decision, including forwarded launches from `session/remote.rs`. Map `lane_collision` and `lane_unreadable` to exit 2 with the holding lane or reason. Accept a nonblank single-line override from typed input or `--lane-override` and require equality if both are supplied. An override applies only to a Keeper-side lane. Persist it when used. Restart restores a verified original record and retains its keys and base. Ordinary non-writer sessions and unkeyed legacy operator sessions retain their existing behavior.

## Reuse

Reuse `lane_guard::launch_keys`, `lane_guard::scan_runs`, `lane_keeper::admit`, `pg_worker_core::lockfile` and `external_run::Registered`. Keep the existing typed rendering and role-normalization paths. If the dependency has already introduced a reservation owner, extend that implementation.

## Tests

Use separate routing and spawner directories and a barrier in `claude_two_concurrent_launches_of_one_key_admit_one`. Require one registered run and one refusal. `claude_dry_run_leaves_no_reservation` verifies no durable changes and then launches once. `claude_refusal_names_the_holding_lane`, `claude_override_reason_lands_in_the_record` and `claude_restart_is_not_admitted_against_itself` retain the old design coverage. Exercise a registration error, a lost acknowledgement after publish, a stale crashed reservation and a forwarded dry run.

## Non-goals

Changing which roles may run Claude, fleet route order, or converting the legacy Python spawner.

## Acceptance

Run the card check and confirm the five named cases executed. A contender arriving at every boundary must see either the reservation or the admitted run. The pre-registration failure fixture must leave the item launchable again.
