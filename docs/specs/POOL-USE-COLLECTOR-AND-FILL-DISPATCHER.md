# POOL-USE-COLLECTOR-AND-FILL-DISPATCHER

plan_source: supplied keeper digest for plangraph:POOL-USE-COLLECTOR-AND-FILL-DISPATCHER
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 063cfa714482f8ca003a11abfb5bba5ac1d5937471daaf8be9b109f139f2e71f
tree SHA-256: 4795bb02f133658f19894bfbcd70b86e0232417ab5f0082387755aa2ecfbb2bb
evidence_after_deploy: Attach the controller digest with cohort usage and per-leg counts, plus four native admission IDs from the controlled five-card acceptance run.

## Objective

Collect fresh per-leg quota and admissible demand, and fill authorized review slots through the native spawner.

## Decision sources

`rust/worker-core/src/bin/flow-watchdog.rs::deliver` supplies the JSON argv/stdin boundary. Add `PLANGRAPH_POOL_START` using that boundary and a bounded structured dispatch result. Quota observations come from `feeder::pool::pool_use_samples` and its existing quota snapshot history adapter. Resolve each actionable leg ID against a required controller configuration file named by `PLANGRAPH_POOL_LEG_MAP`. It maps canonical route leg IDs to quota provider IDs, for example `{"review-fixture":"codex"}` in a fixture. Admit no inferred match by model label, family name or provider alias. An unmapped leg remains visible without usable pool capacity.

For each canonical review request, obtain the current placement plan via `rust/pg-spawnd/src/placement.rs::route`. Reuse the equivalent planner and route validation while omitting route observation writes for the read-only collector subcommand `pg-spawnd pool-capacity`. Use its `first_leg.id`, confirm that entry in `legs[]`, and read the limit from `seat_admission.legs[leg_id]` via `seat_admission::Policy::from_plan`. Reports from different requests for the same leg must agree on the limit to be actionable. Require an eligible host from the current placement policy and an explicitly mapped pool. Unbounded, unobserved or refused legs have unknown actionable slots. The dispatcher always rechecks admission.

## State and ownership

Keep the canonical request list in the controller state file named by `PLANGRAPH_POOL_REVIEW_REQUESTS`. This is a private input published by the existing authorized review coordinator, with `version: 1` and `requests[]` records containing `item_key`, `epoch`, `review_round`, `base`, `head`, `card`, `prompt`, `writer_families` and `review_of` when available. Configure the collector and dispatcher to read that same file. Each request must match a current Keeper `in_review` detail and an eligible exact review head and round; missing or conflicting detail cannot generate a launch. The snapshot and fill event carry only item/epoch/round/head, observation facts and leg ID. They carry no executable, prompt, card, config path or authority. Re-read the private request file and canonical Keeper details before launch.

`pg-spawnd pool-capacity` resolves the same spawner state as admission via `state::resolve_state` (`PLANGRAPH_SPAWN_STATE`, then `XDG_STATE_HOME/plangraph`, then the normal per-user state). Read native `runs/*/record.json` with `records::run_record_paths` and `read_local_record_at`; on a complete sample use the `seat_occupancy::occupied` rule for nonterminal, non-dry-run review records plus unconsumed, unexpired `seat-slots/<leg>` reservations. Attribute by `seat_admission::leg_of` and deduplicate by `run_id` and reservation token. Use its read-only result without pruning or reserving. An unreadable input or lock contention gives unknown capacity. Publish `admission_slots = max(0, limit - occupied)` only with complete facts. Keep `live` run count separate from reserved occupancy. Keep queued and eligible waiting review counts distinct. Each snapshot row records observation time, reset, coverage and age.

Serialize fills by exact request key `(item, epoch, review_round, head)` in the controller state using the existing lock mechanism. Persist the trusted `pool_fill_id` with the normal native run record before process launch. An ambiguous response checks that record by ID under the same lock; if this cannot determine the outcome, leave the request held for reconciliation. Definitive refusals release the request. Keep existing spawner reservation release and expiration semantics.

## Call paths

The existing `deploy/watchdog/flow-watchdog.service` starts only the checker, and `deploy/manifest.toml:64` holds it as `not_deployed` until there is a collector. Add `ExecStartPre` to run the installed `plangraph flow-snapshot --out` with exactly the same snapshot file as the watchdog `ExecStart`. Preserve the timer, declare the controller role and first-run readback in the manifest, and leave the start hook unset by default. A failed `ExecStartPre` prevents evaluation from an old snapshot. In `flow_snapshot/live.rs::collect`, collect pool input as another optional field. Carry it through `pg_worker_core::flow_collect::assemble` using the shared schema. Unavailable `pool_use` does not suppress independent observations.

The collector invokes the installed `pg-spawnd pool-capacity` with a bounded stdin array of candidate review references. That command reads the trusted request list by key, reads current route and state, and returns the selected leg with slot counts and coverage. The watchdog checks freshness and the shared below-pace predicate (`used_pct < 0.70 * pace_pct`) and emits one durable condition alert. With `PLANGRAPH_POOL_START` configured, send one bounded JSON fill event to the installed `pg-spawnd pool-fill`. Choose at most `min(waiting, admission_slots)` distinct requests per leg, keeping the existing routed order and stable item-key ties. If several quota windows constrain a leg, all must be current and eligible. A later tick can retry a refused request after a new observation.

In `pool_fill.rs`, construct `placement::Args` (`serde_json::Map<String, Value>`) from the canonical request. Set `role: "review"`, `prompt` string, and `card` object with `item` and `diff_ref` (`repo_id`, `base_sha`, `head_sha`, optional paths, or the validated legacy repo/base/head form supported by `placement::route_args`). Forward canonical `writer_families` and `review_of` when present. Set `dry_run: false`, `wait_seconds: 0` and `no_fallthrough: true`. Pass the configured host and resolved state to `spawn::spawn(state, &args, host, &runs)` through its internal pool entry with a typed expected-leg and fill identity, keeping those values outside public Args. Verify the just-computed route still selects the expected leg and call the existing single-leg admission before invoking `Runs::spawn`; use the existing no-queue reservation entry `seat_admission::reserve_now` to refuse immediately if full. Preserve card, route, reviewed-head, family and launch checks. Leave pair or part-manifest review requests to their ordinary orchestrated entry when the single-seat capacity sample cannot account for them. `review_part_launch::start` remains scoped to its existing manifest path.

## Reuse

Use `feeder::pool::pool_use_samples` and the shared worker-core pool schema and pace predicate. Reuse `keeper_events::Client`, `flow_snapshot::live::read_keeper`, `placement::route`, `seat_admission::Policy::from_plan`, `seat_occupancy::occupied`, and `spawn::spawn` through the normal admission sequence. Use `runs::Runs::spawn_using`'s launch-adapter boundary for an in-process fixture or the `PG_SPAWND_ADAPTER` seam in `adapter.rs::command` for a binary fixture. Keep reservation, run creation and result recording real in native tests.

## Tests

`pool_collect_matches_fresh_quota_to_live_and_waiting_legs` invokes `plangraph flow-snapshot` without `--readings`. Use a fixture Keeper HTTP server via `PG_URL` and a temporary `PG_TOKEN_FILE`; use a temporary `QUOTA_SNAPSHOT_DB` in the snapshot schema as in `tests/quota_pool/fixtures.rs`. Seed private request/map files using `PLANGRAPH_POOL_REVIEW_REQUESTS` and `PLANGRAPH_POOL_LEG_MAP`. Put a fixture `pg-spawnd` command first on the collector process's PATH for the CLI boundary, assert `pool-capacity` argv and references, and return a fixture response. The matching real `pg-spawnd pool-capacity` test runs against an isolated `PLANGRAPH_SPAWN_STATE` with actual native run records and reservation files. It injects planner responses using `PG_SPAWND_ADAPTER`, with explicit `first_leg.id`, `legs[]` and `seat_admission.legs`, and counts slot expiry, already-named reservations and running records. Use existing live collection ports for other independent readings.

`five_waiting_at_twenty_percent_queues_one_alert_and_four_requests` drives the watcher with a fresh below-pace reading and four free slots. `five_waiting_starts_four_through_native_admission` drives real `pg-spawnd pool-fill` with the same isolated request/state fixtures. Inject planner/launch responses at `PG_SPAWND_ADAPTER`, supplying a harmless fixture child executable at the launch boundary while preserving `spawn::spawn`, seat accounting, and native run records. Run repeated, overlapping and ambiguous-response events against the same state. Cover replaced heads, mismatched legs, unavailable quota/slots, missing snapshots and disabled hook. Require four distinct native admissions and one waiting card, and no duplicate starts after restart.

## Non-goals

Changing quota accounting, review policy, provider routes or opening live start on every host.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test flow_snapshot pool_`, `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test flow_watchdog_pool`, then `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test pool_fill`. Demonstrate one fixture alert and four distinct admitted runs from the actual dispatcher, with one waiting card remaining. Record the authorized controller digest showing usage, coverage and live/waiting/slot counts by leg.
