# PLACEMENT-R11-ROUTING-PORT

plan_source: Supplied item contract for plangraph:PLACEMENT-R11-ROUTING-PORT, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 1c9745720b20af8f55fda3544020956512badda308196d55e082d48f4b27929c
tree SHA-256: f80108776505f1ec43d9e7a2bacb74df5197852af4f611d88210119658a8548b
evidence_after_deploy: Record the compared function, input generation, covered CLI and daemon entries, and resolved mismatches for every cut. Attach final dependency and deployed import read-back before removing the adapter.

## Objective

Move routing and launch decisions to Rust with staged parity before deleting the Python adapter.

## Decision sources

D-6524, D-6528, D-6530 and D-6598 establish one Rust serving engine with staged parity. R10 controls session compatibility cutover. Baseline policy is the current serving policy, including later paired review and effort rules. Read the existing policy data and exact provider, model, effort and harness catalog inputs. `src/plangraph/planner/routing.py::plan_spawn` and `src/plangraph/spawner/launch_spec.py::build` are authoritative parity references.

The Python planner and launch-spec modules remain importable at this landing. Model admission, benchmark tooling, the package re-exports and test fixtures still import them. Examples include `src/plangraph/model_admission.py:11`, `tools/bench_gate.py:11` and `rust/pg-spawnd/tests/leg_context.rs:59`. Each eventual source-deletion cut requires its own inventory and complete D-7207 caller port. Bootstrap catalog, watchdog and quota migrations keep their separate owner and acceptance. This card supplies on-demand native probe parity. The scheduled probe stays under the Python CLI contract in `docs/specs/LEG-STATE-REPROBED-SO-NO-LEG-STAYS-DOWN-ON-OLD-EVIDENCE.md:23`, which owns the service argv and paired sweep flags. A later unit switch needs its own reviewed scope after scheduled reprobe parity is demonstrated.

## State and ownership

Slice 1 freezes route inputs and compares typed route and seat decisions and refusal rows. Slice 2 freezes launch-spec inputs and compares command, environment contract and planned side effects. The serving side owns publication and launch. Python shadow runs in a disposable state directory, with live writes, leases and process starts disabled. Redact environment values in mismatches. Slice 3 switches the declared Rust and installed callers after parity. The daemon's serving route and launch-spec tools use the native planner and builder after this cut. Retire adapter verbs after their last consumer migrates. Include the scheduled Python probe in that caller audit and preserve its working path. Result IDs, statuses, booking order and refusal semantics survive the mixed-version interval.

## Call paths

E1/E2. Port route and launch decisions behind `rust/pg-spawnd/src/placement.rs::route` and the registered leg catalog in `rust/pg-spawnd/src/leg_ref.rs`. Keep preview, explicit, routed and split review on the same inputs. Preserve family admission, pins, tier, required tools, context, risk and availability.

E3. Preserve the response and side-effect ordering at `rust/pg-spawnd/src/launch.rs`. Compare state directory create/sweep plans, host admission, command construction and refusal serialization with separate stores.

E4. Migrate the Rust CLI callers in this card and exercise the installed daemon with no Python adapter for native route and launch. Use the verified Python consumers in the read set as compatibility controls, including tools, embedded Python and package-level imports. A fresh full import inventory is a prerequisite of any later deletion card. Check remaining imports and deployed consumers when planning later deletion.

E5/E6. Add `probe --all-reviewers` to `rust/pg-spawnd/src/run_query_cli.rs::installed`. The shipped executable forwards argv to the daemon at `rust/pg-spawnd/src/bin/plangraph-spawn.rs:19`. Add the optional boolean `all_reviewers` to Rust-only MCP discovery in `rust/pg-spawnd/src/tools.rs::tools`. Both native doors use the same typed selector in `rust/pg-spawnd/src/placement.rs::probe`. Accept the union of explicit `--leg` IDs, `--all-writers` and `--all-reviewers`, including any combination. Validate unknown explicit IDs before selection. Visit active explicit and writer candidates in catalog order, then append routed reviewer candidates. Deduplicate by leg ID and keep the initial selection's profile, including the named Hydrogen rule. The reference selector is `src/plangraph/spawner/leg_probe.py:615` and `src/plangraph/spawner/leg_probe.py:632`.

Resolve the per-leg timeout from the explicit option, then `PLANGRAPH_LEG_PROBE_TIMEOUT_S`, then 180 seconds, using the finite positive validation at `src/plangraph/spawner/leg_probe.py:131` and `src/plangraph/spawner/leg_probe.py:621`. Resolve it once for the sweep. From the final deduplicated roster, use `max(30 seconds, N × (per-leg timeout + 15 seconds))` as the outer CLI and MCP watchdog budget, where `N` is the number of selected legs. Retain the existing 15-second margin per leg for overhead and cleanup. Apply the budget at the actual execution boundary, including any adapter subprocess. Use checked duration and deadline arithmetic and refuse an unrepresentable budget before launching. This replaces the fixed sweep clamp at `rust/pg-spawnd/src/placement.rs:239`. Keep each leg's own timeout and bounded cleanup. Release the sweep's owned resources on watchdog expiry. The Python schedule at `deploy/systemd/plangraph-review-probe.service:11` retains its own command and systemd bound.

Carry the probe result envelope and its CLI exit status through the probe-specific path. A successful sweep exits 0, an ordinary failed sweep exits 1, and a nonempty sweep with every row in `host-not-ready` exits 3 in either output mode. With `--json`, print the full result on stdout. In text mode, print one stdout line per row in result order. Limited and down skips render as `ID skipped=limited until RESET` or `ID skipped=down until RESET`. Format a valid reset like Python's UTC ISO 8601 output, with `+00:00` and six fractional digits when the microseconds are nonzero. Use `unknown` for a missing or unformattable reset. Other rows render as `ID ok=True|False REASON SECONDSs`, using exactly two decimal places for seconds. Probe parameter refusals print the existing JSON envelope with `status: refused`, `refusal: ParameterRefused`, `error` and `exit_code: 2` on stdout in both modes and exit 2. CLI argument syntax errors retain the usage path. These formats follow `src/plangraph/spawner/cli.py:414`, `src/plangraph/spawner/cli.py:420` and `src/plangraph/spawner/leg_probe.py:142`. MCP returns the normal result envelope for completed sweeps, including exit 3, and retains native parameter error handling for invalid selectors. Keep probe outcomes out of the route and spawn error conversion at `rust/pg-spawnd/src/placement.rs:60`. Verify Rust-only discovery and update the existing Rust catalogue parity assertions while preserving the frozen shared catalogue.

## Reuse

Use the existing transport and JSON contracts, catalog schema and route-policy data. The benchmark evidence and utility-shadow item owns the exact catalog generation and evidence contract. Retain S1 and S2 admission as prerequisites to the final launch swap.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/tests/review_route_policy.rs`, `rust_planner_matches_legacy_route_for_review_writer_and_research` drives daemon route with matching fixed inputs and an isolated parity process.
- **E2**, new test in a changed file, `rust/pg-spawnd/tests/benchmark_rows.rs`, `route_port_preserves_benchmark_identity_and_refusal_evidence` drives tuple lookup, role eligibility and distinct failure classes.
- **E3**, new test in a changed file, `rust/pg-spawnd/tests/placement_tools.rs`, `route_and_launch_shadow_leave_live_state_untouched` drives adapter route and launch-spec requests with disposable state.
- **E4**, new test in a changed file, `rust/pg-spawnd/tests/placement_spawn.rs`, `native_route_and_launch_run_without_python_adapter` drives installed CLI and daemon after compatibility migration.

- **E5**, new test in a changed file, `rust/pg-spawnd/tests/placement_tools.rs`, `installed_review_probe_preserves_all_reviewers_selector` drives the installed CLI and MCP probe with at least two selected fixture legs and a 40-second per-leg timeout. Mix explicit IDs with each sweep flag and then with both. Assert catalog order, deduplication, initial profile, timeout forwarding and the Rust `tools/list` selector. Run success, ordinary failure, parameter refusal and all-host-not-ready cases with and without `--json`. Assert exact exits and the corresponding stdout, including both skip formats, valid and unknown reset times, two-decimal rows and the refusal envelope in both modes. Assert MCP returns the same host-not-ready rows, and cover a mixed sweep to prove it retains the ordinary failure exit.
- **E6**, new test in a changed file, `rust/pg-spawnd/src/placement_validation_tests.rs`, `probe_sweep_budget_scales_with_selected_legs` drives the production sweep budget handoff through a deterministic clock and fake executor. Use two consecutive 35-second legs with a 40-second per-leg timeout and assert both finish and the executor receives a 110-second bound. Verify the 180-second default gives 390 seconds for two legs, six 120-second legs get 810 seconds, and overflow refuses before execution. Keep the fixture free of wall-clock waits.

## Non-goals

Provider registry edits, live utility activation, Python module retirement, the scheduled probe cutover and the bootstrap/watchdog switch have separate scope. The benchmark-evidence and earlier utility-shadow contracts own shared catalog-generation and shadow evidence.

Document this cut in `docs/spawner/ROUTING-PORT.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_route_policy --test benchmark_rows --test placement_tools --test placement_spawn --test serve_cli && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd tools::tests && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd probe_sweep_budget_scales_with_selected_legs` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Resolve each docs-map placeholder before writer scope is installed. Derive the canonical filename from the corresponding source pattern using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. New patterns cover `rust/pg-spawnd/src/route_planner.rs`. Map to the affected documentation already listed in the write set.
