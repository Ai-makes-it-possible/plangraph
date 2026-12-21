# KEEPER-BASELINE-S0-COMMAND-CI

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:KEEPER-BASELINE-S0-COMMAND-CI` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 114182c227eec93235a3897690adc3a84fb7ac96fe7d44903ba52be21776d4a1
- tree SHA-256. 205e375eb994e4e2fa50a659207f41eae3b9b0ec823513185075f8a497e72c13
- evidence_after_deploy. Record both reports from the keeper host using the configured telemetry_reader account and the parity job plus ci-gate results on the same candidate.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Make the existing keeper-only Rust baseline and its PostgreSQL parity check a repeatable protected gate.

## Decision sources

`rust/plangraph-cli/src/baseline.rs` forwards to the installed binary. `rust/pg-telemetry/src/main.rs` requires PostgreSQL and the reader DSN file. `rust/pg-telemetry/src/lib.rs::quote_schema` validates schema identifiers before connection. The existing parity step runs in the selected `pytest-postgres` shard (`.github/workflows/tests.yml:820`, `:933`), with required fixture output. Main contains the command and that parity step under commits `830ca15c8` and `7f2d71ca8`. The contract names `rust-postgres` and requires explicit selection for telemetry and schema changes. The router's Gate-Edit D-id is a prerequisite for implementation of protected files.

## State and ownership

A job owns its disposable database and the test role setup. Runtime uses the configured telemetry_reader DSN through a private file and read-only transaction. A missing address, an invalid address or zero executed parity cases fails a selected run. Keep the database address out of output. Preserve the protected base's authority over job requirements and exact-head landing results.

## Call paths

The baseline CLI continues through the existing Rust launcher and pg-telemetry binary. Keep the existing contract tests for backend and schema validation. Future wiring touches `.github/workflows/tests.yml` select outputs, job and `ci-gate`, the Rust selector in `rust/plangraph-cli/src/ci_select`, and landing identity in `deploy/ci-watch/matrix.toml` consumed by `rust/plangraph-cli/src/land/main_gh.rs::matrix_from_toml`. Enforce the required job in `rust/plangraph-cli/src/land/go_verify.rs::full_jobs`, also called by `rust/plangraph-cli/src/land/go_collect.rs:161`. Keep the existing commit-status parser outside this change. Workflow edits belong to a separately authorized implementation; this spec batch changes text only.

Keep the complete job acceptance predicate, job/refusal identity and pinned matrix use in `rust/plangraph-cli/src/land/go_verify.rs::full_jobs`. Both protected matchers keep covering that file (`rust/plangraph-cli/src/land/go_verify.rs:21–29,186–193` and `tools/ci_commit_gate.py:105`). The future Gate-Edit covers the workflow and verifier; it leaves Python untouched.

## Reuse

Reuse the current database fixture and parity assertion from `.github/workflows/tests.yml:933–944` and `rust/pg-telemetry/tests/postgres.rs::keeper_queries_share_the_full_graph_and_report_unknown_idle`. Before changing suite flags, extract selection output from `ci_select/command.rs` (396 lines), pytest command assembly from `entry.rs` (394), and selection evidence from `facts.rs` (378) into the card's submodules. Extract only `rust/plangraph-cli/src/land/go_verify.rs::run_cli` presentation into the declared sibling module and re-export it so the CLI caller stays unchanged. Keep parsing the evidence and invoking the same protected verifier. Bring the verifier within the 400-line repository coding target through compact, behavior-preserving cleanup inside the protected file. Split the existing full-job fixtures from `go_verify_tests.rs` into its new child module before expanding coverage. Keep the changed Rust sources within 400 lines. Add an independent workflow/matrix fixture. Keep the existing `rust/pg-telemetry/tests/cli.rs` controls for invalid schema and non-Postgres backends.

## Tests

`keeper_schema_and_telemetry_select_rust_postgres` drives the actual CI selector on a schema path, a telemetry path and an unrelated file. `ci_gate_requires_selected_rust_postgres` checks failed, skipped, missing and green outcomes with a selected matrix, plus legitimate unselected skip. `telemetry_parity_refuses_absent_database` asserts red on missing or empty test address. Keep `keeper_queries_share_the_full_graph_and_report_unknown_idle` as the restricted-reader control, both locally and in the authorized workflow.

`landing_requires_selected_postgres_job` covers the protected verifier's exact-attempt allowed and refused results. `keeper_postgres_job_matches_workflow_and_landing_matrix` binds the workflow job and matrix entry by identity.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `keeper_schema_and_telemetry_select_rust_postgres` | `rust/plangraph-cli/src/ci_select/input_tests.rs` | changed |
| X2 | `ci_gate_requires_selected_rust_postgres` | `rust/plangraph-cli/src/ci_select/policy_tests.rs` | changed |
| X3 | `telemetry_parity_refuses_absent_database` | `rust/pg-telemetry/tests/postgres.rs` | changed |
| X4 | `landing_requires_selected_postgres_job` | `rust/plangraph-cli/src/land/go_verify_tests/postgres_jobs.rs` | new |
| X5 | `keeper_postgres_job_matches_workflow_and_landing_matrix` | `rust/plangraph-cli/tests/keeper_baseline_ci_matrix.rs` | new |
| X6 | `keeper_queries_share_the_full_graph_and_report_unknown_idle` | `rust/pg-telemetry/tests/postgres.rs` | changed |

## Non-goals

Keep baseline metric changes in the history item. Preserve the rest of the existing PostgreSQL testing, repository rules and unrelated CI job selection.

## Acceptance

Run the card checks, the landing job enforcement fixtures and the matrix consistency test on the candidate. Check the 400-line coding target for the changed Rust modules and run the actual file-size checker. Gate acceptance on a recorded Gate-Edit decision and one observed required parity job plus ci-gate run. The authorized keeper-host readback proves role, schema and both report keys.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Does the router approve a dedicated `rust-postgres` job? Default proposed: get a Gate-Edit decision for the named job and move the existing parity invocation into it. Option: ask the router to amend the item to accept the existing PostgreSQL job and authorize explicit telemetry selection there. Reconcile the card if that alternative is chosen.
- Does the keeper host already provision `telemetry_reader` with the current two-report grants? Default proposed: verify via the authorized host readback and reuse them. Option: route a separately approved role or grant change if the readback fails.
