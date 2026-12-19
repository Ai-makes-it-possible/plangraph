# OR-REGISTRY-RECONCILE-RUST-DISPATCH

- plan_source. Keeper item `plangraph:OR-REGISTRY-RECONCILE-RUST-DISPATCH` and checkpoint 2 of slice 2 in `docs/specs/OR-REGISTRY-RECONCILE.md`.
- base commit. 9749e0e0c74e0e0c915b77842dc61dbcf18afa0b
- card SHA-256. a6183166367749c1082a62d1fd9082c4fc3bdda8561ecf631853250ce1a203f1
- tree SHA-256. 5cc906138b913823759753d394d4227ef539918cd05327257ad4f4440aef2dc5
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
- D-7289 ships route, admission, launch revalidation and legacy deletions in one checkpoint. A split requires a named order dependency. File or PR size alone does not split the checkpoint. The inventory below binds the implementation card and tree to the planner head.

### Cutover sequence

1. Resolve default, installed and restored bindings and use `project_candidates` before ranking. Preserve role, cost, context, risk, benchmark, liveness and review seat policy and order.
2. Route the installed CLI, source CLI and MCP through the same Rust plan and launch owner. Preserve exit codes, JSON shape, pin semantics and owner reads. Route and preview stay read-only.
3. Revalidate the current binding when preparing and rendering a launch, then again on dequeue, resume and retry. Check the actual process target before the launch marker. Refusal uses the existing permit and checkout cleanup. Preserve retry ownership, caps and attempt IDs.
4. Move all live callers before deleting the old Python bodies, imports and exports. D-7207/D-7222 allows a single literal Python-to-Rust invocation in the port commit. Keep that line available for the legacy CLI entry. Port any remaining Python caller that requires a new call line across the same Rust boundary. Replace legacy test coverage before deleting the superseded assertions.

### Production callers

Port moves a Python operation or switches a Rust caller to shared admission. Delete retires the body and its references in the same checkpoint. Keep retains the named caller or independent operation and its interface.

| File | Symbol and disposition |
| --- | --- |
| `src/plangraph/planner/legs.py` | delete `leg_active`; port `routed_review_legs`, `review_route_pool`, `research_route_pool`, `claude_fallback_legs`, `explicit_only_skips`, `resolve_harness`, `resolve_legs`, `own_harness_legs`, `harness_skips`, `refuse_foreign_pin`, `load_legs`, `role_leg`, `bound_legs`, `opencode_counterpart`, `unmet_need`, `launch_model` and the default, explicit and readiness row data; keep render-only facts with a single catalog owner |
| `src/plangraph/planner/routing.py` | delete `route_card`, `plan_spawn` and their retired imports and exports; port `Route`, `SpawnPlan`, `hand_picked`, `next_after_failure`, `pick_window_class`, `catalog_tiers`, `effective_estimate` and the ranking, validation and plan serialization used by the old entry points; keep independently used benchmark and exception exports |
| `src/plangraph/planner/service.py` | port `gate_card`, `route_for_card` and `pack_for_card` with existing stored-card permissions, result shape and readiness behavior; keep `import_batch` and unrelated helpers |
| `src/plangraph/planner/shadow.py` | port `route_with_shadow`, including the advisory answer and durable decision append; keep decision reads and outcome/summary operations |
| `src/plangraph/planner/phase.py` | port `plan_phase` and `startable` callers of the routed result; keep the phase schema and policy |
| `src/plangraph/planner/__init__.py` | delete replaced `route_card`, `route_for_card`, `pack_for_card` and `gate_card` exports, imports and transitive exports of retired route helpers; keep independent planner exports |
| `src/plangraph/keeper/api_routes.py` | port `_phase_plan` at the existing authorized API endpoint and retain its role and repository checks |
| `src/plangraph/planner/seats.py` | port plan-side `pick_seats`, writer/context exclusions and alternate selection used by `plan_spawn`; keep independent identity and diagnostic readers |
| `src/plangraph/keeper/coverage.py` | port `uncovered` to the shared seat coverage policy and keep the `writer_families` evidence reader |
| `src/plangraph/planner/route_policy.py` | port the planner-side policy reads and candidate rules, including role, pinned review policy and effort resolution; keep independent role/reporting readers through the shared policy implementation |
| `src/plangraph/routing_support/leg_state_flag.py` | delete `service_plan` after both reader paths move; port fallback provenance and `HungBoundary.rank` use; keep reader setup for retained diagnostics |
| `src/plangraph/routing_support/liveness.py` | port routing `credential_skip_reason`, `read_leg_model`, `unavailable`, `require_available` integration; keep non-admission telemetry |
| `src/plangraph/spawner/service.py` | delete `SpawnService._route` and `_spawn` plus retired imports; port `SpawnService.route`, `_given_writers`, `_continue_writer` (fixer launch), `_spawn_check` and admission refusal publication; keep run reads and unrelated management |
| `src/plangraph/spawner/seat_spawn.py` | delete `SeatSpawnMixin.spawn`, `_spawn_seats`, `_launch_leg` and `fresh_spawn` after callers move; port `admit`, `admit_writer_batch`, `admit_spawn`, queue helpers, `_prepare_leg_prompt`, `_leg_prompt`, `_unbounded_leg_prompt` and resume of admitted local/overflow dispatch; keep independent result annotations and diagnostics |
| `src/plangraph/spawner/seat_artifact.py` | port `launch_seat_slots` and `finish_smart_group` fallback dispatch; keep independently used group result readers |
| `src/plangraph/spawner/base_fresh.py` | port `admitted_spawn` wait/admission handoff and fresh-base validation used by `SeatSpawnMixin.spawn`; keep independent run receipt readers |
| `src/plangraph/spawner/runner.py` | delete `SpawnerRunner.spawn` and the dynamic `_route`/`_spawn` overrides in `spawn_service`; port rendering preparation and final dispatch, retry, redaction and process bookkeeping used by them; keep cancel, steer, status, reaping and standalone runner observations |
| `src/plangraph/spawner/target.py` | delete `admit_leg`; port `resolve_target`, `resolve_launch_target`, `strict_pin`, `effective_leg` and corresponding imports; keep `quota_paused` callers on shared quota authority |
| `src/plangraph/spawner/launch_spec.py` | port `build` from target selection through render preparation and `fresh_main` spawn handoff; delete calls to `admit_leg` and `SpawnerRunner.spawn`; keep standalone preflight and diagnostics with independent callers |
| `src/plangraph/spawner/cli.py` | port `main` route, spawn, probe, resume and recheck branches including writer snapshot, explicit/prompt-file placement and foreground/group wait; delete `_supervise` and route/spawn parsing branches after the Rust target is ready; reserve the one Python call line for module entry compatibility |
| `src/plangraph/spawner/mcp.py` | port `MCPSpawnerServer.call_tool` route, spawn and probe dispatch to the Rust server, then delete replaced branches, retaining independent MCP tools and registration |
| `src/plangraph/spawner/leg_probe.py` | port `probe`, `before_launch`, `probe_served_legs`, `probe_many` and `route_probe_scope` admission/selection; keep diagnostics and evidence extraction not bound to a dispatch |
| `src/plangraph/spawner/overflow.py` | port `local_unserved_models`, `remote_spawn`, `native_spawn`, `native_queue_card`, `native_launch_checks` and readmitted worker placement; keep independently used host readiness facts |
| `src/plangraph/spawner/remote_ps.py` | port `resume_run` admission/replay and remote dispatch target; keep result, cancel and steer transports |
| `src/plangraph/spawner/doctor.py` | port `_diagnose.route` and `_diagnose.probe_role` through the admitted route/probe operations; keep independent checks |
| `src/plangraph/spawner/mcp_limits.py` | keep guard predicates and receipt readers; use the Rust admission deadline on migrated tool verbs |
| `src/plangraph/spawner/bench_entry.py` | keep `benchmark_options` contract as the oracle for the Rust benchmark reader |
| `src/plangraph/spawner/notify.py` | keep `_spawn_head`, `spawn_command` and rendered resume/wait hints with the compatible CLI |
| `src/plangraph/spawner/stall_watchdog.py` | keep `spawn_service` caller for completion retries |
| `src/plangraph/spawner/stall_probe.py` | keep `spawn_service` caller for cancellation |
| `src/plangraph/spawner/stuck_watch.py` | keep `spawn_service` callers for cancellation and proven kill |
| `src/plangraph/spawner/host_ready_source.py` | keep `live_runner` runner capability diagnostics outside dispatch; port its concrete launch-time backend check together with the probe owner |
| `src/plangraph/spawner/prompt_input.py` | keep prompt sources and errors through the Rust CLI parser, preserving absolute path and byte limits |
| `src/plangraph/spawner/sessions_store.py` | keep the `quota_paused` reader used by non-spawn sessions |
| `src/plangraph/keeper/store_cards.py` | keep independent `rule_level` and `log_level_lowering` card checks |
| `tools/plangraph-spawn.py` | keep `main` import as the source launcher entry while the compatibility call line owns dispatch |
| `rust/pg-spawnd/src/tools.rs` | keep `dispatch` as the MCP owner; route its route/spawn/probe calls through the ported boundaries |
| `rust/pg-spawnd/src/dispatch_catalog_input.rs` | project explicit and inferred catalog bindings into live tier, score and writer-snapshot inputs |
| `rust/pg-spawnd/src/dispatch_catalog_input/keeper.rs` | rank supplied current candidates for authorized stored cards and spawn plans under the card's context, risk and capability rules |
| `rust/pg-spawnd/src/dispatch_catalog_input/order.rs` | apply the final role, sibling and native review order after the benchmark pass |
| `rust/pg-spawnd/src/dispatch_probe/scope.rs` | select named, bundled writer and scheduled review probe targets from current bindings |
| `rust/pg-spawnd/src/placement.rs` | port `route`, `route_args`, `native_spawn`, `checkout_spawn`, `probe`; delete `spawn_adapter` and `native_call` after checkout and native admission ports; keep independent `owner_control` |
| `rust/pg-spawnd/src/adapter.rs` | keep `command`, `Adapter::run`, `Adapter::run_input` and scoped execution for remaining diagnostics; delete superseded gateway route and spawn adapter plumbing |
| `rust/pg-spawnd/src/run_query_cli.rs` | port `installed`, `spawn_options` and `spawn` to typed native route/spawn/probe/resume dispatch; keep `execute`, `compat` for unrelated verbs and JSON result semantics |
| `rust/pg-spawnd/src/leg_ref.rs` | port `admit` and `AdapterCatalog::legs` to fresh installed rows, including binding facts for pins; keep `resolve_leg`, mode, role rules and exact alias handling |
| `rust/pg-spawnd/src/spawn.rs` | port `spawn`, `cover_with_fallback`, `fallback_seats` and refusal record projection to the admitted plan before worker reservation |
| `rust/pg-spawnd/src/runs.rs` | port `Runs::spawn_using` and `Runs::start_prepared` to check selected and rendered facts before prompt or checkout creation and preserve binding identity in `RunSpec` |
| `rust/pg-spawnd/src/launch.rs` | port `LaunchAdapter::request_for_launch` over the admitted request and rendered target with no legacy admission; keep pipe limits, preflight and independent render inputs |
| `rust/pg-spawnd/src/errors.rs` | port `ToolError::into_error_data` and `refused_record_error` to serialize the stable transport refusal without changing the existing refusal fields |
| `rust/pg-spawnd/src/review_retry.rs` | port `prepare`, `retry_transport`, `next` and `advance` to re-admit without resetting retry ownership or count; keep `hook_with_group` and `witness` |
| `rust/pg-spawnd/src/seat_admission.rs` | port `Live::route`, `reserve_now`, `admit_review_route` and `admit` paths to require current plan binding on dequeue; keep existing queue and permit ownership |
| `rust/pg-spawnd/src/seat_fallback.rs` | keep `Followup::start`, `start_seats` and `cover` through `Runs::spawn` with the selected alternate binding, preserving bounded seat replacement |
| `rust/pg-spawnd/src/review_part_cli.rs` | keep `dispatch` at the split review door, using the same route and launch admission paths |
| `rust/pg-spawnd/src/review_part_families.rs` | keep `dispatch` and `add_family_alternates`, which pass plans to `LaunchAdapter::request_for_launch` and the managed split executor |
| `rust/pg-spawnd/src/review_part_launch.rs` | keep `start` through `Runs::start_prepared` with the part attachment |
| `rust/pg-spawnd/src/review_part_executor.rs` | keep `run`, reconciling current scope and records through `review_part_launch::start` |
| `rust/pg-spawnd/src/work_mode_settings.rs` | keep `settings` through `placement::route` |
| `rust/pg-spawnd/src/cli_review.rs` | keep `select`, `cwd` and `isolate`, with selection fed only eligible bindings |
| `rust/pg-spawnd/src/launch_io.rs` | keep `capture` and its subprocess limits; port the launch-spec fixture if the renderer moves |
| `rust/pg-spawnd/src/dispatch_resume_remote.rs` | resolve the owner SSH or WSL route and project acknowledged rounds |
| `rust/pg-spawnd/src/native_writer_remote_resume.rs` | keep the owner protocol and share request validation with the installed client |
| `rust/pg-spawnd/src/review_part_attempt.rs` | choose only eligible saved alternate legs when a split binding is refused |
| `rust/pg-spawnd/src/dispatch_resume_cli.rs` | port local installed resume and recheck to the native owner request and keep its acknowledged round and record response |
| `rust/pg-spawnd/src/native_writer_review_route.rs` | port native writer route preview and preserve structured empty-route deferral |
| `rust/pg-spawnd/src/native_writer_tool.rs` | check the actual Codex target when the saved writer PATH is resolved on fresh and resumed turns |
| `rust/pg-spawnd/src/native_writer_review.rs` | port `review_cli`, `scoped_review_record_verdict` and native writer review launch to the installed Rust entry; keep the existing joined review and evidence semantics |
| `rust/pg-spawnd/src/main.rs` | keep `main` installed dispatch; register new internal route and launch modules |
| `rust/pg-spawnd/src/cli.rs` | keep `execute` and `run` owner-query dispatch; port native entry parsing when needed for route and launch |
| `rust/pg-spawnd/src/serve.rs` | keep `serve_unix`, `serve_windows`, `spawn_session` and run registry lifecycle at both socket transports |
| `rust/pg-spawnd/src/shim.rs` | keep `run` and `bridge` as the MCP socket relay |
| `rust/worker-core/src/routing_policy.rs` | port launch-time admission with `project_candidates` and `CandidateProjection::require_binding`; keep one permanent eligibility predicate |
| `rust/worker-core/src/run/supervise.rs` | port `RunSpec`, `validate`, `launch_error` and `start` as needed to carry the typed denial and preserve record shape |
| `rust/worker-core/src/run/monitor.rs` | port `monitor` and `attempt` to revalidate after permit acquisition before writing a launch marker |
| `rust/worker-core/src/run/supervisor.rs` | keep `Supervisor::start` and `claim_run` ownership, binding and recovery disposition |
| `rust/worker-core/src/host_launch.rs` | keep `launch`, `launch_with_state`, `launch_inner`, `launch_using` and `classify` through target-side MCP admission |
| `rust/worker-core/src/turn_budget/poll.rs` | keep the compatibility `wait` caller, which does not dispatch |
| `rust/worker-core/src/lib.rs` | keep module registration and register new planner or binding modules |
| `rust/plangraph-cli/src/review.rs` | port `spawner_command`, `run_route`, `spawn_one_seat` and `review_group` calls to the installed Rust entry; keep the ordinary CLI review owner and exit behavior |
| `rust/plangraph-cli/src/review_fallback.rs` | keep `recover` and `retry_transport` through `spawn_one_seat` with the selected binding |
| `rust/plangraph-cli/src/feeder/adapters.rs` | port `Adapters::launch` to the installed Rust entry; keep `spawner_listing` read-only behavior |
| `rust/plangraph-cli/src/land/cli.rs` | use the installed dispatcher for the land review command |
| `rust/plangraph-cli/src/land/delta.rs` | port `ReviewPacket::dispatch` review commands to the installed Rust door; keep scoped joined review |
| `rust/plangraph-cli/src/routing_policy/keeper.rs` | assemble authorized phase plans and determine startable cards from routed facts |
| `rust/plangraph-cli/src/routing_policy.rs` | keep `selected_seats` and `run`; declare `mod keeper` here and wire the stored-card and phase callers through it |
| `src/plangraph/planner/review_order.py` | port `review_key`, `catalog_tiers` and `catalog_score` consumers of route order facts |
| `src/plangraph/planner/benchmarks.py` | port `benchmark_for_leg`, `rank_ineligible`, `current_facts`, `current_index_version` and data loading for native routes; keep the independent benchmark tool's compatibility export |
| `src/plangraph/routing_support/resolver.py` | keep `get_catalog_models` and `loaded_catalog_seed_sha` catalog and diagnostics reads; native routing consumes the same installed facts |
| `src/plangraph/routing_support/clients.py` | keep `build_command`, `build_child_env` and `build_routing_envelope_headers` as behavior oracles; port any replaced launch rendering code once all callers move |
| `src/plangraph/spawner/clients.py` | keep the compatibility module alias to the shared renderer |
| `src/plangraph/spawner/resolver.py` | keep the compatibility module alias to the shared catalog reader |
| `rust/worker-core/src/run/group.rs` | preserve `Launcher::launch` process ownership and pass the shared checked executable into the launch |
| `rust/worker-core/src/routing_policy/executable.rs` | resolve the child executable with platform search directories and feed that same path to refusal checks and launch |
| `rust/worker-core/src/review_split.rs` | keep `dispatch_review_parts` serialized part dispatch to the admitted Rust owner |
| `rust/pg-spawnd/src/review_part_reserve.rs` | claim split-review capacity before refreshing the binding and advancing to an eligible alternate |
| `rust/plangraph-cli/src/routing_policy/benchmark.rs` | load installed SQLite benchmark snapshots for routing without altering the database |

The checkout tier, route-card, ordering and review seat callers use the same Rust projectors as the standalone commands through `routing_ffi.rs::pg_routing_projection`. Host sync and candidate CI artifacts publish that library with the dispatcher. The work-mode writer snapshot uses the same direct projection. The bundled probe scope supplies the scheduled-sweep classification used by quota recovery. Keep `tests/test_leg_state_flip.py` at its original no-subprocess boundary.

### Legacy fixture dependencies

The Rust test harness uses `rust/test_support/python.rs::spawnd_binary` for candidate dispatcher discovery during the port.

Complete these migrations before deleting `plan_spawn`. The affected Python fixtures use in-process defaults or import a helper whose module loads those defaults. Replace the affected mechanics in Rust, then remove the corresponding Python definitions and imports. Preserve independent assertions in mixed files.

| File | Symbol and disposition |
| --- | --- |
| `tests/conftest.py` | port `fixed_catalog_rows` as explicit empty catalog inputs to Rust ordering fixtures, then delete the Python fixture once its last caller moves |
| `tests/registry_route_util.py` | port fixture users of the module-level `plan_spawn` import, `_service`, `_Runner`, and `use_projected_overflow_config`; delete the retired import and helpers after their callers move |
| `tests/mechanics_legs.py` | port `install_fallthrough_legs` and `fallthrough_legs` to injected role-bearing Rust catalog rows |
| `tests/historical_legs.py` | port `historical_zen_legs` and `without_d4196` to explicit fixture rows without mutating planner defaults |
| `tests/test_review_admission_overflow.py` | port `config`, the local-versus-overflow tests, and the absent-config refusal using the compatibility projection fixture |
| `tests/test_spawner_overflow_caps.py` | port `registry` and its overflow launch and admission consumers before retiring the helper import; keep independent cache and capacity assertions |
| `tests/test_spawner_queue_drain.py` | port `room`, the queue and cancellation cases using it, and `test_queue_closes_when_wait_leaves_local_admission`; preserve independent stale-record readers |
| `tests/test_spawner_seat_cwd_round2.py` | port both overflow fixture callers and preserve all explicit-checkout placement assertions |

### Documentation coverage

Whenever a planned docs-map rule lands, remove its source from `docs-map.d/unmapped.json` in the same change if the source appears in the inventory. Recheck every planned rule against the committed inventory. Keep the inventory sorted and preserve every path that remains uncovered.

### Legacy Python tests

Port the listed gateway assertions and setup to the Rust route, admission, launch or ownership fixture for the same door. Delete the replaced Python tests after parity. Keep assertions that exercise independent behavior.

| File | Symbols to port |
| --- | --- |
| `tests/test_a3_hardening.py` | `test_invalid_timeout_never_starts_child`, `test_json_skip_diagnostics_keep_stdout_pure`, `test_success_accounts_for_untried_and_policy_skipped_legs` |
| `tests/test_admission_overflow.py` | `cli_mixin`, `test_cli_mixin_admits_once`, `test_cli_route_validates_before_overflow`, `test_direct_cli_below_floor_attempts_overflow`, `test_native_spawn_cli_returns_nonzero_for_zero_exit_refusal`, `test_no_config_below_floor_refuses_spawn`, `test_orchestration_cli_remote_first`, `test_orchestration_local_spawn_record`, `test_orchestration_route_record`, `test_unnamed_spawn_launches_on_the_admitted_drive` |
| `tests/test_bench_required.py` | `plan`, `test_equal_score_review_siblings_preserve_input_order`, `test_missing_ranked_last_in_tier`, `test_provider_qualified_rows_reach_legs_and_missing_stays_eligible`, `test_review_gaps_include_filtered_policy_legs`, `test_review_route_declares_unmeasured_agy_leg_without_blocking_strict_review` |
| `tests/test_benchmark_data_contract.py` | `_violations` |
| `tests/test_claude_child_env.py` | `drive_spawn`, `test_launch_plan_skips_the_haiku_leg_on_a_host_without_claude`, `test_writer_cargo_lease_lasts_until_verified_exit` |
| `tests/test_claude_stream_render.py` | `run_review` |
| `tests/test_cost_context.py` | `test_launch_maps_real_oversized_diff_refusal`, `test_launch_maps_strict_prompt_bound_before_runner` |
| `tests/test_dispatch_refusal.py` | `test_refusal_notifies_parent_once_with_run_leg_reason` |
| `tests/test_gateway_witness.py` | `test_job_session_tags_keep_uuid_entropy`, `test_runner_review_seat_on_omniroute_is_witnessed_from_call_log`, `test_sol_gateway_witness_for_every_route_leg` |
| `tests/test_gemini_flash_retired.py` | `test_cli_refuses_retired_target`, `test_hydrogen_tools_review_launches_in_head_checkout`, `test_no_diff_review_keeps_hydrogen_when_other_seats_unavailable`, `test_retired_separator_variants_refused_before_target_resolution`, `test_spawner_review_routes_hydrogen_in_retired_flash_position` |
| `tests/test_harness_own_first_route.py` | `review_route`, `routed`, `test_agy_claude_fallback_writer_needs_its_client_when_codex_is_limited`, `test_service_spawn_refuses_a_foreign_pin_without_a_reason` |
| `tests/test_harness_recorded_per_run.py` | `test_service_launch_stamps_the_record_before_the_client_starts` |
| `tests/test_host_ready.py` | `test_local_served_legs_calls_only_models_listed_by_this_host` |
| `tests/test_jev_attempt_thread.py` | `test_hanging_jev_does_not_delay_production_decisions`, `test_routing_state_is_independent_of_rule_route` |
| `tests/test_leg_claude_haiku.py` | `test_anthropic_writer_excludes_every_claude_family_review_leg`, `test_claude_or_anthropic_writer_never_gets_haiku`, `test_review_route_ends_with_haiku_for_mimo_writer` |
| `tests/test_leg_expiry.py` | `test_d3605_sol_routes_implement_never_review`, `test_disabled_leg_stays_inactive`, `test_load_legs_ignores_legacy_expires`, `test_omniroute_expired_or_down_no_route_or_override`, `test_temporary_stop_uses_planner_clock_and_has_one_state` |
| `tests/test_leg_grok_muse.py` | `test_explicit_grok_requires_reason_and_still_works`, `test_explicit_muse_requires_reason_and_still_works`, `test_grok_never_automatic_even_if_lifted`, `test_grok_review_only_and_distinct_family`, `test_muse_never_automatic_even_if_lifted` |
| `tests/test_leg_json_fields.py` | `test_json_effort_reaches_implement_route_and_saved_record` |
| `tests/test_leg_liveness.py` | `test_commit_probe_and_timeout`, `test_execute_probe_falls_through` |
| `tests/test_leg_probe_budget.py` | `test_local_lease_refusal_persists_the_terminal_attempt` |
| `tests/test_leg_probe_d3465.py` | `test_every_harness_client_is_launched_with_the_explicit_cwd` |
| `tests/test_leg_probe_sandbox.py` | `_spawn_writer` |
| `tests/test_leg_probe_w1.py` | `test_named_writer_leg_with_all_reviewers_keeps_writer_probe`, `test_review_probe_coverage_equals_review_route`, `test_review_probe_selects_routed_legs_and_excludes_failed_from_route`, `test_scheduled_agy_probe_books_quota_and_skips_next_run`, `test_scheduled_agy_probe_clears_a_model_limit_within_an_hour`, `test_scheduled_agy_reprobe_claims_the_pool_and_preserves_new_limits` |
| `tests/test_leg_served_ids.py` | `test_unserved_deepseek_never_starts_child` |
| `tests/test_leg_snapshot_fallback.py` | `test_service_route_records_snapshot_error_and_uses_declared_state`, `test_service_route_requires_real_codex_quota_for_claude` |
| `tests/test_leg_state_flip.py` | `boundary`, `test_dead_reader_declared_and_reported`, `test_factory_preserves_adapter_and_hung_rank`, `test_fixture_disabled_reader_matches_main_plan`, `test_off_byte_identical`, `test_off_injected_readers_identical_to_main`, `test_storeless_dead_reader_preserves_reported_status` |
| `tests/test_legs_removed_models.py` | `test_route_implement_across_token_scales_never_returns_removed_leg_ids`, `test_route_never_returns_removed_leg_ids`, `test_route_review_across_writer_families_never_returns_removed_leg_ids` |
| `tests/test_luna_review_leg.py` | `test_kimi_harness_does_not_make_kimi_a_routed_leg`, `test_luna_eligible_for_other_written_prs`, `test_luna_excluded_for_gpt_written_prs`, `test_luna_never_writes` |
| `tests/test_mimo_provider_policy.py` | `test_spawn_starts_nothing` |
| `tests/test_mimo_verdict_timeouts.py` | `test_mimo_verdict_seat_passes_review_role_to_thresholds` |
| `tests/test_muse_fix_round1.py` | `test_a_muse_writer_gets_no_muse_seat`, `test_a_smart_review_is_joined_by_the_muse_seat_never_replaced`, `test_d7192_a_subq_writer_gets_deepseek_as_second_seat`, `test_d7192_second_seat_is_subq_then_deepseek`, `test_the_spawn_service_hands_the_leg_bounds_to_the_launch` |
| `tests/test_opencode_isolation_go.py` | `test_disabled_and_fallback_routes`, `test_disabled_skips_have_evidence`, `test_resolution_preserves_harness`, `test_review_provider_only`, `test_runner_refuses_disabled_resolution`, `test_service_refuses_disabled_combo`, `test_tools_review_launch_preserves_checkout_and_enables_read_and_tests` |
| `tests/test_opencode_served_witness.py` | `_run_leg`, `test_cancelled_monitor_task_removes_ocdata_dir`, `test_dry_run_review_leg_removes_ocdata_dir`, `test_locked_store_read_does_not_stall_the_monitor_loop`, `test_render_refused_review_leg_removes_ocdata_dir`, `test_title_flag_before_any_prompt_positional`, `test_title_flag_on_opencode_leg_and_not_on_plain_leg` |
| `tests/test_orchestrate_claude_last.py` | `test_orchestrate_claude_leg_last_even_when_only_it_is_measured` |
| `tests/test_placement_planning.py` | `test_direct_plan_accepts_sampled_placement`, `test_direct_plan_records_placement_gap`, `test_fallback_refusal_preserves_original_and_placement`, `test_orchestration_production_local_record`, `test_research_refusal_names_token_limits_and_each_limited_leg`, `test_research_uses_declared_limit_in_a_smaller_window`, `test_research_uses_orchestrate_model_policy`, `test_research_web_gate_uses_resolved_harness`, `test_route_does_not_sample_admission` |
| `tests/test_planner_jev_questions.py` | `test_review_levels_are_exactly_what_routing_can_produce`, `test_routing_state_carries_the_inputs_jev_needs`, `test_routing_state_is_clipped_to_the_cap`, `test_routing_state_never_leaks_secret_card_fields`, `test_rule_answers_match_a_window_pinned_route`, `test_rule_answers_match_the_tagged_route`, `test_rule_answers_match_the_untagged_route` |
| `tests/test_planner_jev_shadow.py` | `route_for`, `test_decision_is_unchanged` |
| `tests/test_planner_pack_admission.py` | `test_card_that_fits_the_leg_only_without_a_tail_is_refused_at_the_gate`, `test_retry_without_the_route_stays_in_the_cap_of_an_admitted_card`, `test_shipped_leg_default_first_pack_equals_the_retry_prefix`, `test_small_leg_admission_uses_the_tail_allowance_of_the_default_retry` |
| `tests/test_planner_phase.py` | `test_jev_routing_rows_land_in_the_keeper` |
| `tests/test_planner_routing.py` | `route`, `test_90000_goes_256k_and_only_legs_with_that_window`, `test_alternate_limit_lookup_restricted_to_agy_harness`, `test_card_window_class_is_respected`, `test_exclude_families`, `test_implement_benchmark_highest_cx_still_writer_order_and_skips_limited`, `test_measured_window_changes_eligibility`, `test_no_estimate_or_no_leg_raises`, `test_no_implement_plan_leg_has_claude_family`, `test_over_leg_max_request_drops_leg`, `test_over_window_share_for_fixed_class_has_no_route`, `test_overflow_upgrades_one_class_only`, `test_pick_window_class_boundaries_floor_and_too_big`, `test_promote_skips_absent_tier`, `test_review_levels`, `test_risky_tag_removes_trains_on_data_legs_with_reason`, `test_route_card_applies_rule_33_floor`, `test_small_estimate_goes_128k_qodercli_first`, `test_subtasks_bump_pushes_window_class`, `test_tier_order_beats_list_order_in_custom_legs`, `test_unavailable_first_leg_falls_to_next_free`, `test_usage_limit_empty_tried_single_leg_tier_waits`, `test_writer_order_d2683_review_order_unchanged`, `test_writer_order_d2683_unavailable_skipped`, `test_writer_order_d2683_writer_family_exclusion` |
| `tests/test_planner_service.py` | `gate`, `test_exact_tier_checks_inject_leg_table`, `test_keeper_readiness_does_not_enable_implementation_fallbacks`, `test_pack_includes_write_content_and_hides_heldout`, `test_pack_needs_a_window_class`, `test_route_for_card_prefers_qodercli` |
| `tests/test_planner_shadow.py` | `rules_of`, `test_answerer_failure_is_logged_and_ignored`, `test_answerer_mutation_does_not_leak_to_the_caller`, `test_enabled_with_no_resolved_log_path_writes_nothing`, `test_enabled_without_answerer_writes_nothing`, `test_env_on_and_fake_answerer_write_one_decision_row`, `test_flag_and_log_path_resolve_from_the_environment`, `test_heldout_check_and_card_text_never_reach_the_log`, `test_off_by_default_writes_nothing_and_returns_the_rules_route`, `test_record_outcome_appends_outcome_joined_by_summarize`, `test_shadow_disagreeing_never_alters_the_returned_route`, `test_summarize_joins_counts_across_rows`, `test_unwritable_log_path_is_swallowed` |
| `tests/test_prod_checkout.py` | `test_spawn_record_has_code_tree_identity` |
| `tests/test_prompt_file.py` | `spawn_args` |
| `tests/test_providers_file.py` | `test_cx_counterpart_uses_effective_registry_reserve`, `test_malformed_limits_keep_imports_working` |
| `tests/test_question_bridge.py` | `test_dispatch_wait_event_and_no_continuation`, `test_monitor_skips_unchanged_writer`, `test_spawn_without_card_delegates` |
| `tests/test_redact_parity.py` | `test_python_spawner_run_preserves_allowlisted_shas_in_stdout_tail_and_livelog` |
| `tests/test_redact_source_mode.py` | `capture` |
| `tests/test_registry_fu.py` | `test_card_refusal_names_missing_estimate_tokens`, `test_cli_route_error_saves_one_refused_record`, `test_cli_spawn_seats_prints_group`, `test_excluded_writer_family_override_leaves_no_audit_line`, `test_mcp_card_schema_names_estimate_tokens`, `test_opencode_go_qwen_never_a_seat`, `test_plan_spawn_review_without_writer_refuses` |
| `tests/test_registry_route.py` | `fixed_route_table`, `test_claude_written_high_gets_luna_and_qwen`, `test_default_policy_seats_deepseek_for_review`, `test_explicit_policy_argument_wins`, `test_high_needs_two_families_per_part_incl_non_claude`, `test_override_with_catalog_harness_spawns`, `test_override_without_catalog_harness_is_refused`, `test_policy_env_path`, `test_route_skips_banned_and_off_families`, `test_route_skips_paused_harness_per_role`, `test_seat_coverage_in_route_dict`, `test_seat_excludes_every_writer_family`, `test_seat_never_shares_family_with_a_single_writer`, `test_uncoverable_parts_are_an_error` |
| `tests/test_registry_seats.py` | `fixed_seat_table`, `inline_seat_table`, `test_all_legs_inline_failed_reports_reasons`, `test_bad_diff_ref_refused`, `test_base_exception_seat_still_saves_the_group`, `test_inline_failure_does_not_decide_a_launched_run`, `test_inline_only_leg_skipped_without_diff_ref`, `test_inline_only_seat_gets_diff_inlined`, `test_keeper_writer_names_exclude_their_legs`, `test_live_policy_every_writer_family_routes_or_names_why`, `test_one_seat_refusal_keeps_the_other_seat`, `test_review_without_writer_family_is_refused`, `test_seat_records_carry_own_coverage_and_group`, `test_seats_flag_needs_review_without_model`, `test_spares_use_keeper_families`, `test_unknown_writer_family_is_refused`, `test_writer_spelled_anthropic_excludes_claude_legs` |
| `tests/test_review_gpt_native_codex_leg.py` | `route`, `test_agy_account_limit_keeps_native_codex_review_leg_available`, `test_claude_written_diff_routes_gpt_first_in_codex` |
| `tests/test_review_inline_seat.py` | `test_toolless_judge_launches_without_document_review` |
| `tests/test_review_launch_windows.py` | `test_review_spawn_skips_edit_baseline_and_hides_console`, `test_writer_spawn_keeps_edit_baseline` |
| `tests/test_review_legs_d3552.py` | `test_implement_route_still_skips_banned_and_off`, `test_review_route_keeps_lifted_families`, `test_review_xiaomi_writer_yields_two_new_leg_seat_families` |
| `tests/test_review_method.py` | `test_dispatch_scope`, `test_finding_1_spawner_paths_convert_settings_errors`, `test_finding_1_unused_imports_and_single_helper`, `test_finding_4_routing_plan_spawn_settings_error`, `test_finding_7_runner_spawn_keyword_and_single_guard`, `test_finding_8_cli_review_scope_rejected_on_non_spawn`, `test_production_path_card_phase_batch_refuses_per_fixer`, `test_production_threshold_paths_pass_card`, `test_spawn_scope` |
| `tests/test_review_order.py` | `test_big_pickle_uses_the_registered_glm_family_and_policy`, `test_injected_catalog_is_the_only_tier_and_admission_snapshot`, `test_partial_benchmarks_do_not_pin_unmeasured_families`, `test_partial_benchmarks_keep_each_cost_tier_and_measured_order` |
| `tests/test_review_probe_codex_limit.py` | `_probe_one` |
| `tests/test_review_probe_opencode_limit.py` | `_run`, `test_a_limit_frame_after_a_partial_answer_is_still_limited_through_the_real_runner`, `test_any_skipped_row_does_not_fail_the_sweep` |
| `tests/test_review_probe_own_harness.py` | `test_an_explicit_leg_id_is_never_switched_to_another_harness`, `test_every_routed_review_leg_is_spawned_through_its_own_harness`, `test_pinned_client_leg_is_chosen_without_admitting_a_disabled_first_match` |
| `tests/test_route_agy_reset.py` | `plan`, `test_agy_gpt_oss_review_only_and_cross_family`, `test_free_and_subscription_before_paid_deepseek` |
| `tests/test_route_claude_effort_legs.py` | `plan`, `test_agy_prefixed_model_prefers_the_seat_leg`, `test_agy_prefixed_model_resolves_to_its_leg`, `test_claude_seat_refused_for_a_claude_run_named_by_review_of`, `test_codex_seat_refused_for_writer_named_by_review_of`, `test_plan_spawn_skip_accounting_unchanged`, `test_research_pin_checks_web_on_the_launch_harness`, `test_service_route_lists_explicit_legs`, `test_spawnable_legs_follow_a_rebound_default_table` |
| `tests/test_route_codex_usage_limit.py` | `test_a_codex_probe_that_exits_7_with_the_reply_limits_every_codex_leg_and_is_named`, `test_the_route_skips_the_cx_legs_as_limited_until_and_admits_sonnet` |
| `tests/test_route_free_first.py` | `fixed_catalog`, `test_agy_skipped_while_out_of_quota`, `test_claude_writer_fallback_only_while_every_codex_leg_unavailable`, `test_cli_route_implement_gpt_first_no_claude_writer`, `test_cli_route_review_mimo_first`, `test_codex_writer_aliases_and_cross_family_review_routes`, `test_custom_claude_implement_roles_cannot_route`, `test_d6310_route_orders_low_risk_and_families`, `test_default_plan_reads_catalog_once`, `test_default_qwen_disabled_and_gpt_review_families`, `test_explicit_catalog_snapshot_never_reads_ambient_catalog`, `test_explicit_catalog_snapshot_preserves_admission`, `test_fixed_implement_sol_across_tiers`, `test_fixed_review_order`, `test_fixed_rows_ignore_conflicting_ambient_catalog`, `test_haiku_last_across_tiers_and_measurements`, `test_implement_lead_independent_of_writer_order`, `test_main_policy_gpt_first_and_retained_routes`, `test_policy_banned_free_legs_stay_skipped`, `test_renamed_and_second_haiku_remain_last`, `test_review_mimo_first`, `test_review_order_rule_350_mimo_pro_then_flash_then_326`, `test_route_and_refusal`, `test_route_sol_unavailable_keeps_tier_writer_order`, `test_writer_order_d2683_implement_first_seven`, `test_writer_order_privacy_excludes_training_sol`, `test_writer_order_sol_family_excluded` |
| `tests/test_route_implement_policy.py` | `test_default_writer_refusal_falls_through_to_agy`, `test_implement_claude_aliases_use_canonical_family`, `test_implement_defaults_effort_and_fallback_without_override`, `test_implement_family_exclusion_over_all_catalog_rows`, `test_implement_renamed_operator_claude_fails_closed`, `test_registered_model_proves_family_without_lifting_claude_aliases` |
| `tests/test_route_order_d6652.py` | `implement`, `review`, `test_agy_quota_states_share_the_gemini_pool`, `test_d7209_antigravity_claude_quota_is_independent_of_hydrogen`, `test_d7209_claude_is_an_all_role_fallback`, `test_glm_53_flash_retired_from_all_routes`, `test_implement_route_unchanged_gpt_first`, `test_review_route_does_not_use_subscription_for_a_paused_agy_client`, `test_review_route_subscription_when_agy_client_missing`, `test_review_route_subscription_when_agy_sonnet_limited`, `test_subq_savant_large_context_research_and_audit_leg`, `test_the_route_returns_to_codex_when_codex_serves_again`, `test_the_run_record_carries_reason_codex_limited` |
| `tests/test_route_policy_review_choice.py` | `test_d6550_claude_fallback_reads_booked_provider_quotas`, `test_d6550_routes_native_writer_hydrogen_and_sensitive_review`, `test_disabled_leg_never_a_route_option`, `test_f10_group_launch_uses_smart_alternates_then_the_other_required_seat`, `test_f10_native_workspace_uses_the_weak_pair_after_a_bounded_stop`, `test_glm_is_an_admitted_review_option`, `test_gpt_exact_diff_mimo_repository_seat`, `test_large_review_falls_through_small_window_with_reason`, `test_mimo_pro_reviews_with_repository_tools_not_inline`, `test_native_review_route_requires_repository_tools`, `test_plan_spawn_card_sandbox_contract`, `test_plan_spawn_danger_full_access_precedes_client_probe`, `test_review_route_never_offers_qwen_max`, `test_route_card_danger_full_access_is_refused` |
| `tests/test_route_rank_rules.py` | `plan`, `test_fallback_legs_pass_the_same_filter`, `test_price_and_served_model_rules_fire_from_catalog_and_measurement_rows` |
| `tests/test_route_round3.py` | `assert_review_seat_safety`, `test_each_role_falls_through_failed_and_limited`, `test_review_same_family_table_order`, `test_seats_use_review_route`, `test_spawn_uses_declared_request_bound_for_a_1m_leg` |
| `tests/test_route_seat_slot_family.py` | `service`, `test_alias_duplicate_seat_families_refused`, `test_both_slots_skip_without_sharing_spare_family`, `test_recorded_snapshot_skips_probe_before_unwitnessed_opus_fallback`, `test_reroute_updates_slot_before_fallback_launch_or_save`, `test_resolved_duplicate_family_leaves_second_slot_unfilled`, `test_resolved_slot_family_in_answer_and_record`, `test_route_cannot_fill_two_families_names_reason`, `test_route_names_anthropic_second_family_without_reordering`, `test_same_family_spares_are_owned_by_one_slot_with_alternates`, `test_same_family_spares_cannot_fill_both_slots`, `test_second_slot_fallback_discloses_anthropic`, `test_snapshot_auth_refused_in_plan_and_run_record`, `test_spare_writer_family_is_never_launched`, `test_stopped_seat_is_failed_without_labeling_nonseat_legs`, `test_stopped_seat_keeps_status_and_carries_provider_stop`, `test_two_family_refusal_names_seated_and_missing_families`, `test_unfilled_slot_names_distinct_family_refusal`, `test_unknown_adapter_skip_has_named_reason` |
| `tests/test_run_exit_live.py` | `test_real_exit_http_marker_retry` |
| `tests/test_run_exit_notify.py` | `test_real_child_exit` |
| `tests/test_run_prompt_record.py` | `test_guard_counts_exact_sites`, `test_run_call_sites_require_prompt_record` |
| `tests/test_run_prompt_record_seams.py` | `test_guard_checks_exact_allowlisted_call`, `test_guard_rejects_every_argument_form`, `test_probe_expectation_rejects_recorded_call` |
| `tests/test_run_watchdog.py` | `test_bad_env_timeout_refused_before_launch`, `test_refused_before_launch` |
| `tests/test_seat_findings_last.py` | `test_disabled_models_still_validated`, `test_disabled_override_matches_runner`, `test_explicit_client_mismatch_refused`, `test_live_skip_precedes_typed_disabled_entries` |
| `tests/test_seat_no_verdict.py` | `test_forced_leg_warning`, `test_live_implement_initial_chosen_leg_none`, `test_real_spawn_warning_selection`, `test_routed_warning_absent` |
| `tests/test_seat_path_fixes.py` | `test_inline_only_plain_card_dry_run_path_parity` |
| `tests/test_seat_tag.py` | `test_final_runner_config_and_mimo_witness` |
| `tests/test_seat_wait_record_retry.py` | `test_given_family_and_review_of_review`, `test_missing_writer_family`, `test_review_family_overlap_and_empty_fallback` |
| `tests/test_secret_redaction.py` | `test_replayed_prompt_capture` |
| `tests/test_spawn_admission_render.py` | `test_runner_records_admitted_by_render` |
| `tests/test_spawn_cancel_d3505.py` | `test_d3505_cross_process_cancel_stops_the_leg_loop` |
| `tests/test_spawn_cli.py` | `test_bounded_wait_and_private_record`, `test_breaker_503_fails_run_without_same_leg_retry`, `test_cancel_real_child`, `test_check_role_accepts_the_remote_empty_prompt_file_form`, `test_check_role_cli_needs_no_prompt_or_model_leg`, `test_check_role_refuses_without_a_plangraph_cli_for_the_preflight`, `test_check_role_refuses_without_a_registry_interpreter`, `test_cli_wait_detaches_sleeping_child`, `test_gateway_envelope_and_redaction`, `test_harness_quota_falls_through`, `test_non_evidence`, `test_override_and_unknown_review`, `test_records_and_review`, `test_replan_and_all_limited`, `test_transport_only_fallthrough` |
| `tests/test_spawn_cli_probe_text.py` | `test_scheduled_probe_binds_catalog_leg_and_alerts_once_per_outage`, `test_scheduled_probe_exit_status` |
| `tests/test_spawn_cli_quota_result_codex.py` | `test_route_leaves_the_codex_lead_writer_for_another_writer` |
| `tests/test_spawn_control_bytes.py` | `test_launch_spec`, `test_none_role_refused`, `test_service` |
| `tests/test_spawn_plan.py` | `fixed_catalog`, `test_benchmark_within_tier_only`, `test_card_required`, `test_disabled_leg_stays_listed_but_never_routes`, `test_non_provider_stops_do_not_mark`, `test_orchestrate_role_routes_opencode_first`, `test_seats_and_impossible_fence`, `test_writer_live_limit_reset_and_scope` |
| `tests/test_spawn_win_followup.py` | `test_hydrogen_artifact_without_result_records_no_verdict`, `test_hydrogen_review_completes_with_the_result_reply`, `test_rejected_stdin_never_retries_empty`, `test_runner_agy_stream_result`, `test_runner_long_qoder_uses_existing_stdin_path` |
| `tests/test_spawn_win_render.py` | `test_add_host_keys_not_called_on_refusal`, `test_add_host_keys_receives_needs_gateway_for_mimo_without_root`, `test_parent_env_gateway_key_passthrough_and_no_leak`, `test_render_unresolved_base_url_fails_closed`, `test_sentinel_key_never_leaks`, `test_unresolved_refusal_falls_through_to_next_leg` |
| `tests/test_spawn_win_stdin.py` | `test_dry_run_stdout_no_prompt_text`, `test_hermetic_real_process_stdin_count`, `test_opencode_prompt_via_stdin_and_not_in_argv`, `test_resolve_launch_windows_guard`, `test_timeout_path_with_stdin_kills_and_records_124` |
| `tests/test_spawner_base_fresh.py` | `_supervise_with`, `factory`, `test_admission_timeout_removes_unlaunched_worktree`, `test_admission_timeout_terminates_admitted_children_but_not_prior_runs`, `test_admission_wait_returns_refreshed_record_for_empty_seats`, `test_admitted_spawn_leaves_the_callers_admission_clock_unset`, `test_continuation_rechecks_base`, `test_detached_cli_split_refusal_exits_nonzero`, `test_every_worker_role`, `test_launch_variants_cannot_bypass`, `test_native_spawn_wait_preserves_failed_and_completed_status`, `test_probe_budget_counts_routing_time_spent_before_the_run_record`, `test_review_of_a_fixed_head_on_a_lagging_base`, `test_spawn_attaches_the_saved_refusal_run_id_to_the_exception`, `test_spawn_wait_timeout_does_not_report_a_provisional_native_refusal`, `test_split_writer_refusals_are_waited_and_reported`, `test_stuck_initiating_probe_is_a_leg_skip_not_an_admission_timeout` |
| `tests/test_spawner_base_fresh_worktree.py` | `test_fresh_worktree_does_not_admit_the_stale_caller`, `test_refused_owned_lane_is_reusable_after_origin_advances` |
| `tests/test_spawner_cancel_cross_process.py` | `test_cancel_from_a_second_service_kills_the_child` |
| `tests/test_spawner_cli_catalog.py` | `test_missing_legs_registered_for_utility`, `test_writer_snapshot_scores_real_legs_from_seed_catalog` |
| `tests/test_spawner_remote_ps.py` | `test_remote_resume_ack_clears_previous_outcome` for literal and embedded NUL prompts, plus stale and unreachable WSL owner results |
| `tests/test_spawner_context_guard.py` | `test_dispatch_spawn_builds_the_pack_once_for_its_legs`, `test_service_spawn_builds_the_pack_once_for_its_legs` |
| `tests/test_spawner_context_pack.py` | `test_big_named_file_warns_in_spawn_result`, `test_sliced_big_file_no_warning` |
| `tests/test_spawner_delta.py` | `test_rounds_refused_raises` |
| `tests/test_spawner_delta_r2.py` | `test_failed_review_keeps_leg_not_banner` |
| `tests/test_spawner_doctor.py` | `test_real_service_review_family` |
| `tests/test_spawner_git_config_guard.py` | `test_fix_role_dangerous_mutation_fails_and_removes_key`, `test_mutated_config_on_cancelled_job`, `test_non_git_cwd_ok`, `test_process_benign_config_change_completes`, `test_process_unchanged_config_ok`, `test_sibling_branch_config_is_preserved`, `test_writer_dangerous_mutation_fails_and_removes_key` |
| `tests/test_spawner_hardening_delivery.py` | `test_reap_failure_recorded_not_swallowed`, `test_run_exit_reaps_surviving_grandchild`, `test_tree_killer_invoked_on_exit`, `test_tree_killer_invoked_once_on_timeout_no_double_kill`, `test_tree_killer_permission_error_tolerated`, `test_tree_killer_process_lookup_error_tolerated` |
| `tests/test_spawner_host_bench.py` | `test_exclude_family_flag_and_deprecated_writer_family_alias`, `test_explicit_leg_of_head_writer_family_is_refused`, `test_flag_review_of_and_trailer_families_all_reach_the_spawned_record`, `test_implement_order_unchanged_by_benchmark`, `test_plain_spawn_refusal_keeps_the_skip_list_in_its_own_field`, `test_review_head_writer_trailer_alone_names_the_writer`, `test_review_head_writer_trailer_excludes_its_family_despite_other_exclusion`, `test_routed_host_skip_failure_also_records_the_skipped_field`, `test_seat_refusal_keeps_the_skip_list_in_its_own_field`, `test_trailer_family_is_recorded_as_given_writer_family`, `test_unmapped_leg_no_p` |
| `tests/test_spawner_item_key.py` | `test_item_card_intake`, `test_refusal_item_key`, `test_seat_refusal_identity`, `test_spawn_item_key`, `test_spawn_missing_seat_identity_is_persisted` |
| `tests/test_spawner_kill_own_tree.py` | `test_nt_job_create_failure_through_service_is_terminal`, `test_nt_job_failure_refuses_run`, `test_nt_run_level_kill_incomplete`, `test_spawn_tolerates_process_without_pid`, `test_survivors_fail_run_without_fallthrough_or_second_writer`, `test_unproven_pid_timeout_ends_kill_incomplete_without_blocking` |
| `tests/test_spawner_kill_r3.py` | `test_v2_nt_descendant_created_before_job_assign_is_killed_and_verified`, `test_v4_kill_incomplete_early_return_closes_the_child_transport` |
| `tests/test_spawner_launch_spec.py` | `test_configured_provider_file_binds_route_and_launch` |
| `tests/test_spawner_leg_state.py` | `test_catalog_tier_survives_planning_and_cli`, `test_manual_disable_expiry`, `test_missing_legs_roles_and_probe_evidence`, `test_registered_pool_seats_exclude_claude_writers`, `test_role_automatically_falls_back` |
| `tests/test_spawner_limit_fallthrough.py` | `test_recorded_refusal_books_and_runs_next_leg` |
| `tests/test_spawner_model_refusal.py` | `test_route_is_terminal_only_for_claude` |
| `tests/test_spawner_oom_reason.py` | `test_incident_capture_through_monitor_and_production_record` |
| `tests/test_spawner_orphan_slice1.py` | `test_unmocked_cancel_leaves_no_live_descendant`, `test_unmocked_survivor_never_publishes_cancelled` |
| `tests/test_spawner_overflow.py` | `test_local_cli_identical`, `test_native_danger_full_access_refuses_before_placement_or_probe` |
| `tests/test_spawner_paid_last.py` | `test_leg_only_pin_keeps_the_strict_single_leg_plan`, `test_limited_pin_is_skipped_before_spawn_even_after_a_probe_pass`, `test_live_evidence`, `test_paid_pin`, `test_paid_pin_measured`, `test_paid_pin_uses_route_exclusions`, `test_pinned_leg_falls_through_to_the_route_on_a_dead_leg`, `test_pinned_review_ending_ordinarily_never_launches_the_route`, `test_reason_normalization`, `test_record_window_and_corruption`, `test_recorded_down_route`, `use_table` |
| `tests/test_spawner_probe_host_not_ready.py` | `test_partial_host_only_marks_missing_harness`, `test_review_probe_finds_harnesses_with_user_manager_path` |
| `tests/test_spawner_prompt_argv_limit.py` | `test_over_leg_limit_has_named_record_reason`, `test_runner_transport_refusal_is_named` |
| `tests/test_spawner_quota_failfast.py` | `test_agy_account_limit_keeps_other_harnesses_and_accounts_available`, `test_exhausted_codex_pool_skips_every_cx_leg_with_quota_until_and_first_leg_is_next`, `test_leg_is_down_until_the_stated_reset_and_route_skips_it`, `test_pool_at_zero_percent_is_skipped_until_its_reset_and_routes_again_after` |
| `tests/test_spawner_resolver_mcp.py` | `test_runner_dry_run_spawn_and_status` |
| `tests/test_spawner_review_empty_diff.py` | `test_cli_spawn_refuses_before_routing`, `test_empty_diff_fails_the_card_before_any_leg` |
| `tests/test_spawner_review_tools_inline.py` | `test_mimo_service_refuses_invalid_inline_material_before_launch`, `test_reasoning_output_retry` |
| `tests/test_spawner_review_tools_inline_launch_boundary.py` | `test_base_launch_preserves_shield_cancellation`, `test_cancel_marker_only_changes_exhausted_leg`, `test_normal_base_launch_keeps_original_schema`, `test_reasoning_retry_needs_useful_budget`, `test_reasoning_retry_respects_late_terminal_mapping`, `test_reasoning_terminal_saved_at_launch_boundary`, `test_retry_render_refusal_cannot_override_terminal_guard`, `test_review_launch_refuses_placeholder_author`, `test_review_launch_sends_resolved_author_family`, `test_seat_admission_at_launch_boundary`, `test_seat_admission_reports_masked_keeper_conflict`, `test_worker_review_releases_exact_checkout_and_build_target` |
| `tests/test_spawner_round1.py` | `test_cli_bench_required`, `test_envelope_nonce` |
| `tests/test_spawner_run_tree.py` | `test_all_python_entry_records_have_tree_sha_or_reason`, `test_empty_seats_cli_envelope_keeps_main_json_and_exit_code`, `test_fresh_spawn_refuses_handoff_without_parent_admission`, `test_fresh_spawn_releases_context_once_even_after_task_creation`, `test_handshake_timeout_kills_the_supervisor_group` |
| `tests/test_spawner_run_worktree.py` | `test_cli_flag_is_opt_in`, `test_cli_overflow_forwards_worktree_flag`, `test_run_record_and_runner_cwd` |
| `tests/test_spawner_seat_cwd.py` | `service`, `test_admission_off_event_loop`, `test_cwd_validation_off_event_loop`, `test_named_cwd_posts_witnessed_seat_with_artifacts` |
| `tests/test_spawner_seat_cwd_round4.py` | `test_missing_diff_repo_records_parameter_refusal` |
| `tests/test_spawner_seat_fallthrough.py` | `replay`, `test_reasoning_retry_uses_absolute_deadline` |
| `tests/test_spawner_seat_fixes.py` | `test_provider_stop_reason_requires_failed_or_skipped_job`, `test_refusal_record_keeps_the_skip_list_out_of_error` |
| `tests/test_spawner_target.py` | `test_agy_shared_model_prefers_routed_seat_over_orchestrate_only`, `test_matching_disabled_leg_still_refused`, `test_matching_target_preserves_chosen_leg`, `test_mismatched_target_refused_before_leg_admission` |
| `tests/test_spawner_terminal_events.py` | `test_dispatch_timeout_keeps_the_big_file_event` |
| `tests/test_spawner_text_only_toolcall.py` | `test_recorded_output_fails_and_falls_through` |
| `tests/test_spawner_w29b.py` | `test_runtime_unavailable` |
| `tests/test_spawner_win_job.py` | `_run_nt` |
| `tests/test_spawner_witness_env_load.py` | `test_required_plan_refused_before_run_artifacts`, `test_route_gateway_first` |
| `tests/test_spawner_writer_gaps.py` | `test_dispatch_paths` |
| `tests/test_supervisor_log_rotation_gapless.py` | `test_mcp_launch_handler_rotates_without_a_gap` |
| `tests/test_w10_regressions.py` | `test_bench_error_public_entries`, `test_card_cannot_self_assert_exemption`, `test_high_card_cannot_request_one_reviewer`, `test_nonce_orphans_evicted` |
| `tests/test_w11_selection.py` | `test_candidate_json_and_limit`, `test_default_database_cli_mcp`, `test_disabled_writer_never_routed`, `test_tier_first_and_swap` |
| `tests/test_w12_regressions.py` | `test_card_types`, `test_preflight_persisted`, `test_untrusted_doc_flag` |
| `tests/test_w13_regressions.py` | `test_existing_safety_contracts`, `test_limit_exit_distinct_from_benchmark`, `test_refusal_role_and_evidence`, `test_save_failure_preserves_refusal`, `test_typed_exclusion` |
| `tests/test_w16_regressions.py` | `test_automatic_runner_delivery`, `test_invalid_timeout_kills_child`, `test_nonce_capacity_typed`, `test_plan_error_is_not_provider_exhaustion`, `test_selection_skip_keeps_window_evidence`, `test_unknown_variants_refused_by_route_spawn_override` |
| `tests/test_w18_doors.py` | `test_admission_entry_matrix`, `test_override_refusal_has_record` |
| `tests/test_w20_round8.py` | `test_cli_mcp_record_exit_parity`, `test_override_writer_family_excluded`, `test_route_refusal_persisted` |
| `tests/test_w28_regressions.py` | `test_failed_harness_record_tails` |
| `tests/test_w30_regressions.py` | `test_agy_does_not_receive_overlay`, `test_dry_run_never_probes`, `test_explicit_disabled_zen_leg_refused`, `test_explicit_leg_unavailable_one_attempt`, `test_real_binary_unavailable_and_secret` |
| `tests/test_w31a_regressions.py` | `test_all_legs_removed_classification`, `test_attempt_outcome`, `test_explicit_leg_error_rule`, `test_host_readmission_after_provider_stop` |
| `tests/test_w31b_regressions.py` | `test_native_runner_does_not_apply_overlay` |
| `tests/test_w31c_regressions.py` | `test_supervisor_path_and_bounded_stderr` |
| `tests/test_w32a_regressions.py` | `test_entrypoint_attempt_parity`, `test_iteration_cap_for_router_inventing_legs`, `test_missing_harness_recorded`, `test_probe_does_not_block_loop`, `test_repeating_router_terminates` |
| `tests/test_w33a_regressions.py` | `test_host_probe_ticks_and_cleans_env` |
| `tests/test_w36_regressions.py` | `test_unattempted_leg_never_chosen`, `test_windows_fallthrough_tails_and_choice`, `test_windows_process_cmd_resolution` |
| `tests/test_w4_regressions.py` | `test_cancelled_run_stays_cancelled_and_never_falls_through`, `test_running_records_release_every_attempt_job`, `test_watchdog_timed_out_leg_records_its_attempt_row` |
| `tests/test_w8_regressions.py` | `test_bench_typed`, `test_dry_run_nonce_not_retained`, `test_zero_review_requires_exemption` |
| `tests/test_w9_regressions.py` | `test_mid_fallthrough_bench_refusal`, `test_nonce_capacity_evicts_oldest_finished_first`, `test_nonce_removed_on_real_outcomes` |
| `tests/test_win_recorded_cancel.py` | `test_second_service_tree` |
| `tests/test_writer_c_hardening.py` | `test_cli_tuple_list_diagnostics`, `test_risk_reaches_planner_ranking` |
| `tests/test_writer_disabled_d3828.py` | `test_sol_only_and_no_fallback` |
| `tests/test_writer_isolation.py` | `_run_writer`, `test_direct_launch_skips_harness_probe_when_disabled` |

### Rust fixtures

Port adapter setup where the retired route/spawn transport is exercised and keep the observable assertions. Keep independent compatibility and owner-query fixtures.

| File | Symbol and disposition |
| --- | --- |
| `rust/pg-spawnd/src/cli_review_isolation_tests.rs` | port `empty_agy_review_is_fail_with_denied_tool_diagnostics` |
| `rust/pg-spawnd/src/cli_review_tests.rs` | port `stderr_quota_survives_missing_log_and_sonnet_uses_the_model_store` |
| `rust/pg-spawnd/src/launch_tests.rs` | port `review_route_admits_bounded_mimo_pro_repository_tools`, `review_route_mimo_not_served_on_host_advances_to_next_seat` |
| `rust/pg-spawnd/src/leg_ref_admission_tests.rs` | port `explicit_leg_danger_full_access_precedes_catalog`, `legs`, `role_rule_precedes_adapter_and_dry_run` |
| `rust/pg-spawnd/src/named_host_spawn_tests.rs` | keep `check_admission`, `named_host_policy_at_spawn_admission` |
| `rust/pg-spawnd/src/native_writer_placement_tests.rs` | port `repository_review_overflow_launches_at_the_unpublished_head` |
| `rust/pg-spawnd/src/native_writer_tests.rs` | keep `native_remote_receipts_never_probe_or_kill_origin_pids_and_cancel_on_target` |
| `rust/pg-spawnd/src/review_check_receipt_tests.rs` | port `review_check_receipt_refuses_unisolated_start` |
| `rust/pg-spawnd/src/review_part_executor_tests.rs` | port `split_executor_dry_run_uses_valid_cards_and_returns_full_preview_records` |
| `rust/pg-spawnd/src/runs_claim_tests.rs` | port `prepared_start_reports_the_claim_cause_and_preserves_duplicate_text`, `review_record_carries_every_writer_used_by_the_launch_adapter` |
| `rust/pg-spawnd/src/settings_web.rs` | keep `settings_web_serves_page_and_fences_origin_host_and_tool` |
| `rust/pg-spawnd/tests/agy_account_admission.rs` | port `agy_pool_admission_distinguishes_accounts` |
| `rust/pg-spawnd/tests/agy_quota.rs` | port `hydrogen_and_argon_share_one_exposed_limit`, `native_sonnet_and_agy_quota_keys_are_independent`, `provider_stated_resets_are_booked_and_honoured_uncapped` |
| `rust/pg-spawnd/tests/agy_review_spawn.rs` | port `run_review` |
| `rust/pg-spawnd/tests/benchmark_rows.rs` | port `benchmark_rows_keep_effort_harness_provenance_and_missing_values`, `review_route_preserves_benchmark_evidence_and_operator_order` |
| `rust/pg-spawnd/tests/check_role_routing.rs` | port `check` |
| `rust/pg-spawnd/tests/codex_effort.rs` | port `gpt_review_defaults_to_medium_and_explicit_high_requires_a_decision` |
| `rust/pg-spawnd/tests/codex_review_cleanup.rs` | port `codex_review_reaps_hung_tests_before_discarding_its_checkout` |
| `rust/pg-spawnd/tests/common/placement.rs` | port `configured` |
| `rust/pg-spawnd/tests/empty_diff_spawn.rs` | port `empty_registry_diff_refuses_once_before_route_and_launch` |
| `rust/pg-spawnd/tests/fleet_ps.rs` | port `command`, `owner_mcp_spawn_wait_status_and_ps` |
| `rust/pg-spawnd/tests/leg_context.rs` | port `default_writer_route_admits_claude_only_after_both_primary_providers_stop`, `large_card_uses_leg_context_not_the_window_label`, `research_admits_large_requests_with_muse_and_subq`, `research_route_refusal_preserves_per_leg_skips_in_json` |
| `rust/pg-spawnd/tests/mimo_output_cap.rs` | port `output_cap_is_idempotent_and_does_not_refuse_already_disabled_thinking` |
| `rust/pg-spawnd/tests/named_host_overflow.rs` | keep `automatic_overflow_entry_points_retry_with_placement_on` |
| `rust/pg-spawnd/tests/native_tools.rs` | port `native_spawn_refuses_each_missing_tool_before_record_creation` |
| `rust/pg-spawnd/tests/native_writer_mcp.rs` | port `native_mcp_spawn_preserves_dash_prompts_and_reports_adapter_refusals`, `native_mcp_spawn_refuses_oversized_wait_before_admission`, `native_mcp_spawn_wait_reports_settled_refusal`, `new`, `spawn_key` |
| `rust/pg-spawnd/tests/placement_spawn.rs` | port `registered_mimo_diff`, `waiting_spawn_does_not_block_second_connection` |
| `rust/pg-spawnd/tests/placement_tools.rs` | port `unknown_writer_names_survive_the_real_route_adapter`, `with_host` |
| `rust/pg-spawnd/tests/record_item_key_tests.rs` | port `with_events` |
| `rust/pg-spawnd/tests/review_diff_split.rs` | port `spawn_review`, `with_daemon` |
| `rust/pg-spawnd/tests/review_part_memory.rs` | port `large_split_daemon_reuses_one_prior_manifest`, `serve` |
| `rust/pg-spawnd/tests/review_probe_path.rs` | port `probe` |
| `rust/pg-spawnd/tests/review_prompt_argv_limit.rs` | port `test_real_review_child_reaches_leg` |
| `rust/pg-spawnd/tests/review_route_policy.rs` | port `quota_admits_claude_spares_without_replacing_required_review_seats`, `subq_is_last_on_small_cards_and_serves_above_the_ordinary_context_window` |
| `rust/pg-spawnd/tests/run_lifecycle.rs` | port `fleet_review_alert_requires_activity_and_complete_keeper_history`, `review_deadline_stops_a_silent_process_without_sampling` |
| `rust/pg-spawnd/tests/runstate_generation/replay.rs` | port `assert_owner_state_projection`, `setup_transport` |
| `rust/pg-spawnd/tests/serve_cli.rs` | port `tools_list_matches_embedded_fixture` |
| `rust/pg-spawnd/tests/steps_cli.rs` | port `check_role_saves_native_results_and_uses_the_host_toolchain` |
| `rust/pg-spawnd/tests/witness_job_identity.rs` | port `job_session_tags_keep_uuid_entropy` |
| `rust/plangraph-cli/src/feeder/runtime/deadline_tests.rs` | port `deadline_compensates_before_launch_and_retains_after_spawn` |
| `rust/plangraph-cli/src/feeder/runtime/live_tests.rs` | port `readback_discovery_expires_instead_of_using_optional_fallbacks` |
| `rust/plangraph-cli/src/land/build_delta_tests.rs` | port `train_delta_runner_binds_the_review_brief_inside_the_prepared_prompt` |
| `rust/plangraph-cli/tests/central_gateway_cutover.rs` | port `cli` |
| `rust/plangraph-cli/tests/host_sync_rollout/first_cycle.rs` | port `review_fix_spawn_health_submits_a_valid_card_to_the_real_spawner` |
| `rust/plangraph-cli/tests/loaded_catalog_seed.rs` | port `resolver_reports_the_seed_loaded_by_each_process` |
| `rust/plangraph-cli/tests/overflow_placed_base.rs` | port `git` |
| `rust/plangraph-cli/tests/review_part.rs` | port `item_review_plans_pass_go_or_refuse_for_all_writer_combinations` |
| `rust/worker-core/src/turn_budget/mod.rs` | keep `poll_refusal` |
| `rust/worker-core/src/worktree_disk_tests.rs` | keep `disk_guard_waits_for_verification_and_lease_release_even_when_cancelled`, `disk_stop_is_terminal_for_both_dispatchers_without_booking_or_retries`, `parallel_writers_are_stopped_at_shared_cap_and_idle_cache_is_reclaimed` |
| `rust/worker-core/tests/turn_budget_hook.rs` | keep `counter_io_errors_never_block_but_recognized_polling_still_does`, `stdin_entrypoint_counts_and_denies_without_stdout` |
| `rust/worker-core/tests/turn_budget_poll.rs` | keep `ordinary_commands_and_single_exiting_background_wait_pass` |
| `rust/worker-core/tests/turn_budget_poll/comparisons.rs` | keep `remote_comparison_runs_use_real_pre_post_order_and_a_bounded_window`, `unsupported_read_syntax_cannot_hide_sleep_or_snapshot_loops` |

## Reuse

Use the planner's one transport predicate and current `leg_ref.rs` resolution, the existing typed launch refusal, and the real worker monitor lifecycle. Keep one enqueue path and one launch owner across both doors.

## Tests

- `ordinary_review_stops_before_spawn_when_the_installed_route_is_retired` drives `plangraph review` through the built spawner binary with a fake direct credential. The named skip must reach the review caller before it can forward a prompt. `ordinary_review_uses_the_installed_dispatcher_for_route_and_spawn` covers the positive OpenCode Go path.
- `disabled_installed_spawn_pin_refuses_before_the_adapter`, `installed_pins_resolve_retired_ids_and_compatibility_option_prefixes`, and `disabled_native_transport_never_reaches_the_child` cover explicit selectors, named probes, and the MCP transport. Preserve the OpenRouter control and the refusal before rendering or writing a child marker.
- `dequeued_review_skips_rebound_leg_and_admits_fresh_alternate`, `retry_skips_rebound_candidate_and_keeps_attempt_lineage`, and `queued_review_revalidates_when_the_worker_is_granted` exercise the seat queue, retry selection and worker grant with changed bindings. `prepared_nonreview_launch_refuses_a_rebound_worker_binding` verifies the same check for native implement and research launches. `worker_launch_uses_the_canonical_executable_it_checked` covers a retargeted executable alias.
- `saved_writer_path_cannot_rebind_codex_to_retired_transport` checks the executable resolver shared by fresh and resumed writers. `installed_local_resume_and_recheck_use_the_native_owner_without_python` covers the owner acknowledgement and refused round. Also exercise successful local and remote resume with current bindings and preserved attempt lineage before accepting this checkpoint. The source entry is exercised by `resumes_cancelled_run_through_the_checkout_entry`. The remote command and receipt drive the target owner in `remote_origin_resumes_the_same_session_through_the_real_owner`.

## Non-goals

Registry rendering, central rollout, retry backoff and new supervisor/CLI lineage behavior are separate work.

## Acceptance

Verify that the migrated call sites, module exports and CLI invocations match the planner-head inventory. Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test gateway_transport_admission` with the candidate CLI for the end-to-end fixture. Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test gateway_transport_admission` with the candidate spawner binary also built. Exercise ordinary and native doors in the same checkpoint and verify no live caller reaches a retired Python admission body. Verify the committed docs-map coverage and compile the Keeper module from its parent.
