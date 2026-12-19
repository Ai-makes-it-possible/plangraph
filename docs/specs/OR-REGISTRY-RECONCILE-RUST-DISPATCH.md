# OR-REGISTRY-RECONCILE-RUST-DISPATCH

- plan_source. Keeper item `plangraph:OR-REGISTRY-RECONCILE-RUST-DISPATCH` and checkpoint 2 of slice 2 in `docs/specs/OR-REGISTRY-RECONCILE.md`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 9ab737842d9193e66baf43cb93e654f9e61c20fb4b5274c3fd62444e56c52642
- tree SHA-256. 16a08894afe9207af2d617a99abe840ff03d6672e5c5c2e4aeb40e643fc915cf
- evidence_after_deploy. Capture CLI and API route, explicit pin, dequeue, resume and alternate-attempt results from the same candidate and policy revision.

## Objective

Apply the Rust planner to CLI and API routing and admission, then revalidate the executable transport before each real launch. The prerequisite is OR-REGISTRY-RECONCILE-RUST-PLANNER following the merged OR-REGISTRY-RECONCILE slice 1 (D-7262).

## Decision sources

D-c and the typed planner result determine permanent eligibility. Current installed rows override stale enabled rows, and the resolved executable/model must agree with the admitted choice. Read the effective provider, model and harness from the trusted resolver. Retain canonical aliases, current temporary expiry and role policy. A caller-supplied leg or credential cannot authorize a permanently excluded transport.

Keep the route and refusal JSON contracts in slice 2 of `docs/specs/OR-REGISTRY-RECONCILE.md`.

## State and ownership

Route and dry-run are read-only. The launch owner refuses already-stale or inconsistent input before serialization, worker or checkout reservation, or child launch. When the last guard finds a changed binding after reservation, release through `rust/worker-core/src/run/monitor.rs` without writing a launch marker. Never reset retry ownership or count when advancing a route candidate. Keep ordinary CLI ownership where no supervisor finish hook exists.

## Call paths

- Rust native destinations are `rust/pg-spawnd/src/tools.rs::dispatch`, `placement.rs::route`, `::native_spawn` and `::checkout_spawn`. Ordinary review uses `rust/plangraph-cli/src/review.rs::run_route` and `::spawn_one_seat`. At base these still dispatch legacy route or launch preparation through adapters in `rust/pg-spawnd/src/adapter.rs`.
- Cover raw explicit model and harness, explicit leg, selected row, stale queue and restored run, alternate leg and same-leg retry. Check `leg_ref.rs::admit`, `launch.rs::LaunchAdapter::request_for_launch`, `runs.rs::Runs::start_prepared`, `review_retry.rs::prepare` and `::retry_transport`, and the `run/monitor.rs` process boundary. A saved allow decision carries identity so it can be compared but every launch uses current facts.
- D-7289 ships route, admission, launch revalidation and legacy deletions in one checkpoint. A split requires a named order dependency. File or PR size alone does not split the checkpoint. Recheck and close the inventory below at the Rust planner head before attaching the implementation write set.

### Legacy calls and deletions to close at the planner head

| Legacy body in `src/plangraph/` | Live callers to move before deleting the body |
| --- | --- |
| `planner/legs.py::leg_active` | `legs.py` review-leg selection, `planner/routing.py::route_card` and `::plan_spawn`, `spawner/service.py` live-leg filtering, `spawner/target.py::admit_leg`, and the probe and overflow selectors in `spawner/leg_probe.py` and `spawner/overflow.py`. |
| `planner/routing.py::route_card` | Its pinned and ordered calls inside `plan_spawn`, `planner/service.py` (request and stored-card routes), `planner/shadow.py::route_with_shadow` (called by `planner/phase.py`), and the `planner/__init__.py` re-export. |
| `planner/routing.py::plan_spawn` | `routing_support/leg_state_flag.py` (both leg-reader paths) and `spawner/service.py` (explicit review planning). |
| `spawner/service.py::SpawnService._route` and route preparation in `seat_spawn.py::SeatSpawnMixin._spawn_seats` | Ordinary CLI route including writer comparison, service review routes and no-plan spawn paths, seat admission, and the `runner.py::spawn_service` route wrapper and fallback calls. |
| `spawner/service.py::SpawnService._spawn` and `seat_spawn.py::SeatSpawnMixin.spawn` | `spawner/mcp.py`, `spawner/base_fresh.py::admitted_spawn`, ordinary foreground CLI spawn, split-seat launches in `spawner/seat_artifact.py`, recursive seat dispatch and the `runner.py::spawn_service` wrapper. |
| `spawner/target.py::admit_leg` | Explicit and installed-leg resolution within `target.py`, and `spawner/launch_spec.py` direct rendering. |
| `spawner/runner.py::SpawnerRunner.spawn` and `spawner/cli.py::main` route/spawn cases | Rust compatibility placement via `pg-spawnd/src/adapter.rs` and `run_query_cli.rs`, MCP, `service.py` fixer launch, `seat_spawn.py` worker launch, and direct launches from `launch_spec.py` and `leg_probe.py`. Preserve runner operations unrelated to route or launch. |

Include module exports, imports, adapter command entry points and legacy tests of each body in the final deletion inventory. Retain adapter rendering and diagnostics that still have independent callers. Move their admission checks to the shared Rust boundary. Coordinate any `docs/SPAWNER.md` write with its owner.

## Reuse

Use the planner's one transport predicate and current `leg_ref.rs` resolution, the existing typed launch refusal, and the real worker monitor lifecycle. Keep one enqueue path and one launch owner across both doors.

## Tests

- `gateway_transport_admission::disabled_transports_never_dispatch` drives `plangraph review`, the ordinary spawner CLI and MCP route/spawn with injected fake direct credentials. Assert named skips in plan and named refusal for pin, raw model and native Muse executable. Assert no prompt or child marker for denied attempts. Run positive OpenCode Go and OpenRouter cases. The base can send stale and explicit input through different adapter paths.
- `gateway_transport_admission::queued_and_retry_bindings_are_revalidated` injects saved enabled rows and changes installed facts between selection and dequeue, resume or retry. Assert the same refusal and release, followed by a permitted alternate if policy allows. Drive the real queue and supervisor hook with fixture effects.

## Non-goals

Registry rendering, central rollout, retry backoff and new supervisor/CLI lineage behavior are separate work.

## Acceptance

After the Rust planner prerequisite, verify the final call and deletion list against its head. Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test gateway_transport_admission` with the candidate CLI for the end-to-end fixture. Exercise ordinary and native doors in the same checkpoint and verify no live caller reaches a retired Python admission body.
