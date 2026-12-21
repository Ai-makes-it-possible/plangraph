# KEEPER-BASELINE-S0-COMMAND-CI

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:KEEPER-BASELINE-S0-COMMAND-CI` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 4cc5d696892e00a18435e110928be202d9f31d204ba68a4023491e7a890c95f4
- tree SHA-256. 602f058782b7327d4d61e12202ffd0ab933961f293ade783692e15464b929747
- evidence_after_deploy. Record both reports from the keeper host using the configured telemetry_reader account and the parity job plus ci-gate results on the same candidate.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Make the existing keeper-only Rust baseline and its PostgreSQL parity check a repeatable protected gate.

## Decision sources

`rust/plangraph-cli/src/baseline.rs` forwards to the installed binary. `rust/pg-telemetry/src/main.rs` requires PostgreSQL and the reader DSN file. `rust/pg-telemetry/src/lib.rs::quote_schema` validates schema identifiers before connection. The existing parity step runs in the selected `pytest-postgres` shard (`.github/workflows/tests.yml:820`, `:933`), with required fixture output. Main contains the command and that parity step under commits `830ca15c8` and `7f2d71ca8`. The contract names `rust-postgres` and requires explicit selection for telemetry and schema changes. The router's Gate-Edit D-id is a prerequisite for implementation of protected files.

## State and ownership

A job owns its disposable database and the test role setup. Runtime uses the configured telemetry_reader DSN through a private file and read-only transaction. A missing address, an invalid address or zero executed parity cases fails a selected run. Keep the database address out of output. Preserve the protected base's authority over job requirements and exact-head landing results.

## Call paths

The baseline CLI continues through the existing Rust launcher and pg-telemetry binary. Keep the existing contract tests for backend and schema validation. Future wiring touches `.github/workflows/tests.yml` select outputs, job and `ci-gate`, the Rust selector in `rust/plangraph-cli/src/ci_select`, and landing identity in `deploy/ci-watch/matrix.toml` consumed by `rust/plangraph-cli/src/land/main_gh.rs::matrix_from_toml`. Enforce the required job in `rust/plangraph-cli/src/land/go_verify.rs::full_jobs`, also called by `go_collect.rs:161`. Keep the existing commit-status parser outside this change. Workflow edits belong to a separately authorized implementation; this spec batch changes text only.

## Reuse

Reuse the current database fixture and parity assertion from `.github/workflows/tests.yml:933–944` and `rust/pg-telemetry/tests/postgres.rs::keeper_queries_share_the_full_graph_and_report_unknown_idle`. Before changing suite flags, extract selection output from `ci_select/command.rs` (396 lines), pytest command assembly from `entry.rs` (394), and selection evidence from `facts.rs` (378) into the card's submodules. Move `full_jobs` and other verifier-only helpers out of `go_verify.rs`. Split the existing full-job fixtures from `go_verify_tests.rs` into its new child module before expanding coverage. Keep the changed Rust sources within 400 lines. Add an independent workflow/matrix fixture. Keep the existing `rust/pg-telemetry/tests/cli.rs` controls for invalid schema and non-Postgres backends.

## Tests

`keeper_schema_and_telemetry_select_rust_postgres` drives the actual CI selector on a schema path, a telemetry path and an unrelated file. `ci_gate_requires_selected_rust_postgres` checks failed, skipped, missing and green outcomes with a selected matrix, plus legitimate unselected skip. `telemetry_parity_refuses_absent_database` asserts red on missing or empty test address. Run the restricted-reader fixture through both the existing reference control and the authorized workflow.

## Non-goals

Keep baseline metric changes in the history item. Preserve the rest of the existing PostgreSQL testing, repository rules and unrelated CI job selection.

## Acceptance

Run the card checks, the landing job enforcement fixtures and the matrix consistency test on the candidate. Verify the 400-line gate against the future implementation diff. Gate acceptance on a recorded Gate-Edit decision and one observed required parity job plus ci-gate run. The authorized keeper-host readback proves role, schema and both report keys.

## Open questions

- Does the router approve a dedicated `rust-postgres` job? Default proposed: get a Gate-Edit decision for the named job and move the existing parity invocation into it. Option: ask the router to amend the item to accept the existing PostgreSQL job and authorize explicit telemetry selection there. Reconcile the card if that alternative is chosen.
- Does the keeper host already provision `telemetry_reader` with the current two-report grants? Default proposed: verify via the authorized host readback and reuse them. Option: route a separately approved role or grant change if the readback fails.
