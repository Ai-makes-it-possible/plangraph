# PLACEMENT-R11-ROUTING-PORT

plan_source: Supplied item contract for plangraph:PLACEMENT-R11-ROUTING-PORT, batch sb11-1102
base commit: 38e38aaee
card SHA-256: 988ba89ec5fc9e4c9f39704e58bb79360bf0db1f802f7cd3a4e595bc6c90c1e7
tree SHA-256: 39ad15b4e53fb210312f636b93445baa12ee714215dba37ab3d44565750d5423
evidence_after_deploy: Record the compared function, input generation, covered CLI and daemon entries, and resolved mismatches for every cut. Attach final dependency and deployed import read-back before removing the adapter.

## Objective

Move routing and launch decisions to Rust with staged parity before deleting the Python adapter.

## Decision sources

D-6524, D-6528, D-6530 and D-6598 establish one Rust serving engine with staged parity. R10 controls session compatibility cutover. Baseline policy is the current serving policy, including later paired review and effort rules. Read the existing policy data and exact provider, model, effort and harness catalog inputs. `src/plangraph/planner/routing.py::plan_spawn` and `src/plangraph/spawner/launch_spec.py::build` are authoritative parity references.

The Python planner and launch-spec modules remain importable at this landing. Model admission, benchmark tooling, the package re-exports and test fixtures still import them. Examples include `src/plangraph/model_admission.py:11`, `tools/bench_gate.py:11` and `rust/pg-spawnd/tests/leg_context.rs:59`. Each eventual source-deletion cut requires its own inventory and complete D-7207 caller port. Bootstrap catalog, watchdog and quota migrations keep their separate owner and acceptance. This card owns the installed review-probe switch after native probe parity.

## State and ownership

Slice 1 freezes route inputs and compares typed route and seat decisions and refusal rows. Slice 2 freezes launch-spec inputs and compares command, environment contract and planned side effects. The serving side owns publication and launch. Python shadow runs in a disposable state directory, with live writes, leases and process starts disabled. Redact environment values in mismatches. Slice 3 switches the declared Rust and installed callers after parity. The daemon's serving route and launch-spec tools use the native planner and builder after this cut. Retire any adapter verb whose last declared consumer migrated and retain compatibility verbs with live consumers. Result IDs, statuses, booking order and refusal semantics survive the mixed-version interval.

## Call paths

E1/E2. Port route and launch decisions behind `rust/pg-spawnd/src/placement.rs::route` and the registered leg catalog in `rust/pg-spawnd/src/leg_ref.rs`. Keep preview, explicit, routed and split review on the same inputs. Preserve family admission, pins, tier, required tools, context, risk and availability.

E3. Preserve the response and side-effect ordering at `rust/pg-spawnd/src/launch.rs`. Compare state directory create/sweep plans, host admission, command construction and refusal serialization with separate stores.

E4. Migrate the Rust CLI callers in this card and exercise the installed daemon with no Python adapter for native route and launch. Use the verified Python consumers in the read set as compatibility controls, including tools, embedded Python and package-level imports. A fresh full import inventory is a prerequisite of any later deletion card. Check remaining imports and deployed consumers when planning later deletion.

E5. Add `probe --all-reviewers` to `rust/pg-spawnd/src/run_query_cli.rs::installed`. The shipped executable forwards argv to the daemon at `rust/pg-spawnd/src/bin/plangraph-spawn.rs:19`. Keep one dispatch path. Add the optional boolean `all_reviewers` to Rust-only MCP probe discovery in `rust/pg-spawnd/src/tools.rs::tools` and forward it through the same typed selector in `rust/pg-spawnd/src/placement.rs`. Match the scheduled command at `deploy/systemd/plangraph-review-probe.service:11` for timeout, JSON envelope and exit status. Share selector validation across both doors, including the all-writers control and mutual exclusion with explicit legs. Switch the unit only after E5 proves it can run the native form. Verify the advertised selector and update the existing Rust catalogue parity assertions. The embedded shared catalogue stays compatible with frozen Python consumers. The bootstrap and watchdog files are read-only boundary evidence.

## Reuse

Use the existing transport and JSON contracts, catalog schema and route-policy data. The benchmark evidence and utility-shadow item owns the exact catalog generation and evidence contract. Retain S1 and S2 admission as prerequisites to the final launch swap.

## Tests

- **E1**, new test in a changed file, `rust/pg-spawnd/tests/review_route_policy.rs`, `rust_planner_matches_legacy_route_for_review_writer_and_research` drives daemon route with matching fixed inputs and an isolated parity process.
- **E2**, new test in a changed file, `rust/pg-spawnd/tests/benchmark_rows.rs`, `route_port_preserves_benchmark_identity_and_refusal_evidence` drives tuple lookup, role eligibility and distinct failure classes.
- **E3**, new test in a changed file, `rust/pg-spawnd/tests/placement_tools.rs`, `route_and_launch_shadow_leave_live_state_untouched` drives adapter route and launch-spec requests with disposable state.
- **E4**, new test in a changed file, `rust/pg-spawnd/tests/placement_spawn.rs`, `native_route_and_launch_run_without_python_adapter` drives installed CLI and daemon after compatibility migration.

- **E5**, new test in a changed file, `rust/pg-spawnd/tests/placement_tools.rs`, `installed_review_probe_preserves_all_reviewers_selector` drives the installed CLI and MCP probe with fixture reviewers, timeout and JSON checks. Verify the Rust `tools/list` selector and that the unit invokes the supported command.

## Non-goals

Provider registry edits, live utility activation, Python module retirement and the bootstrap/watchdog switch have separate scope. The benchmark-evidence and earlier utility-shadow contracts own shared catalog-generation and shadow evidence.

Document this cut in `docs/spawner/ROUTING-PORT.md`. The spawner area fragment covers the mapped reference within its line cap.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_route_policy --test benchmark_rows --test placement_tools --test placement_spawn --test serve_cli && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd tools::tests` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Resolve each docs-map placeholder before writer scope is installed. Derive the canonical filename from the corresponding source pattern using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. New patterns cover `rust/pg-spawnd/src/route_planner.rs`. Map to the affected documentation already listed in the write set.
