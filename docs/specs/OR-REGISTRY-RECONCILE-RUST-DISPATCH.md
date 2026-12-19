# OR-REGISTRY-RECONCILE-RUST-DISPATCH

- plan_source. Keeper item `plangraph:OR-REGISTRY-RECONCILE-RUST-DISPATCH` and checkpoint 2 of slice 2 in `docs/specs/OR-REGISTRY-RECONCILE.md`.
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. 15243adffcd66bf9bdf0fd5264dc269bc9ab8b85bab7dbd4d3cc228a7a5259b6
- tree SHA-256. 227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f
- evidence_after_deploy. Capture CLI and API route, explicit pin, dequeue, resume and alternate-attempt results from the same candidate and policy revision.

## Objective

Apply the Rust planner to CLI and API routing and admission, then revalidate the executable transport before each real launch. The prerequisite is OR-REGISTRY-RECONCILE-RUST-PLANNER following the merged OR-REGISTRY-RECONCILE slice 1 (D-7262). Hold this draft until the planner interface and deletion inventory are closed.

## Decision sources

D-c and the typed planner result determine permanent eligibility. Current installed rows override stale enabled rows, and the resolved executable/model must agree with the admitted choice. Read the effective provider, model and harness from the trusted resolver. Retain canonical aliases, current temporary expiry and role policy. A caller-supplied leg or credential cannot authorize a permanently excluded transport.

Keep the route and refusal JSON contracts in slice 2 of `docs/specs/OR-REGISTRY-RECONCILE.md`.

## State and ownership

Route and dry-run are read-only. The launch owner refuses already-stale or inconsistent input before serialization, worker or checkout reservation, or child launch. When the last guard finds a changed binding after reservation, release through `rust/worker-core/src/run/monitor.rs` without writing a launch marker. Never reset retry ownership or count when advancing a route candidate. Keep ordinary CLI ownership where no supervisor finish hook exists.

## Call paths

- Rust native destinations are `rust/pg-spawnd/src/tools.rs::dispatch`, `placement.rs::route`, `::native_spawn` and `::checkout_spawn`. Ordinary review uses `rust/plangraph-cli/src/review.rs::run_route` and `::spawn_one_seat`. At base these still dispatch legacy route or launch preparation through adapters in `rust/pg-spawnd/src/adapter.rs`.
- Cover raw explicit model and harness, explicit leg, selected row, stale queue and restored run, alternate leg and same-leg retry. Check `leg_ref.rs::admit`, `launch.rs::LaunchAdapter::request_for_launch`, `runs.rs::Runs::start_prepared`, `review_retry.rs::prepare` and `::retry_transport`, and the `run/monitor.rs` process boundary. A saved allow decision carries identity so it can be compared but every launch uses current facts.
- Under D-7207 switch each production caller and delete its replaced Python body. The deletion inventory starts at `src/plangraph/planner/legs.py::leg_active` and `routing.py::route_card` and `::plan_spawn`, plus `spawner/service.py::SpawnService._route` and `::_spawn`, `spawner/seat_spawn.py:921`, `spawner/target.py::admit_leg`, `spawner/runner.py::SpawnerRunner.spawn` and `spawner/cli.py::main` route/spawn cases.
- The base also calls these functions in the planner API and shadow path (`src/plangraph/planner/service.py:115`, `:174` and `planner/shadow.py:199`), routing liveness (`routing_support/leg_state_flag.py:53` and `:63`), direct launch spec (`spawner/launch_spec.py:219`), and probe/overflow (`spawner/leg_probe.py:439`, `:633` and `spawner/overflow.py:369`). Include those consumers when locating the last live caller of each Python body. Keep unrelated adapter rendering and diagnostics.
- The parent requires these production paths in one bounded checkpoint. The base adapter catalog still lacks full data and the Python callable inventory spans liveness, rank and role helpers. DEFAULT is to land a dependency-closed Rust route/CLI/API swap before the launch/queue port, with both retaining current admission until the final switch. Alternative is an operator-approved larger checkpoint if it can pass the protected size gate. Close the file list at the planner head before attaching an implementation card. Any `docs/SPAWNER.md` write waits for its current owning PR read-back.

## Reuse

Use the planner's one transport predicate and current `leg_ref.rs` resolution, the existing typed launch refusal, and the real worker monitor lifecycle. Keep one enqueue path and one launch owner across both doors.

## Tests

- `gateway_transport_admission::disabled_transports_never_dispatch` drives `plangraph review`, the ordinary spawner CLI and MCP route/spawn with injected fake direct credentials. Assert named skips in plan and named refusal for pin, raw model and native Muse executable. Assert no prompt or child marker for denied attempts. Run positive OpenCode Go and OpenRouter cases. The base can send stale and explicit input through different adapter paths.
- `gateway_transport_admission::queued_and_retry_bindings_are_revalidated` injects saved enabled rows and changes installed facts between selection and dequeue, resume or retry. Assert the same refusal and release, followed by a permitted alternate if policy allows. Drive the real queue and supervisor hook with fixture effects.

## Non-goals

Registry rendering, central rollout, retry backoff and new supervisor/CLI lineage behavior are separate work.

## Acceptance

Once all door owners and the deletion set are confirmed, run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test gateway_transport_admission`. Build the candidate CLI beforehand for the end-to-end fixture. This draft carries no implementation write authorization pending the checkpoint sizing decision.
