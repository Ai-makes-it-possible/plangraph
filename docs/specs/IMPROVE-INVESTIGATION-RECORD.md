# IMPROVE-INVESTIGATION-RECORD

- plan_source: Keeper item `plangraph:IMPROVE-INVESTIGATION-RECORD` (Keeper digest and D-6677, router rules 0.2a and 3.76).
- base commit: `e75569ca3`.
- card SHA-256: `3e954eba2f650ba53525683b3a64559cf55df374572bc09fe1de6a3d6dca02de`.
- tree SHA-256: `2c585c330c54871380b4629c979f0ee5cd58d60af20006cd07316f9c01952ed7`.
- evidence_after_deploy: Read back an investigation with no article and one with multiple links, one independently attested outcome and a refusal of self-certification.

## Objective

Give each improve-loop investigation one durable eligibility decision and one independently authorized terminal outcome.

## Decision sources

- The RT-OVERSIGHT-IMPROVE-LOOP owns start and abandonment. Prerequisites are the Wave M denominator items LAND-BUILD-TO-GREEN-TIMELINE, THROUGHPUT-TELEMETRY, LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS and PIPELINE-BASELINE-S2-ATTEMPT-VIEWS, with S2 blocked by PIPELINE-BASELINE-S1-GITHUB-INGEST and CI-RED-CLASSIFIER-AUTOFIX. Read their installed data contracts before activation. Rule 0.2a requires design review before implementation. Rule 3.76 requires the evidence or experiment supporting the policy version. Reuse existing oversight and evidence boundaries (`rust/plangraph-cli/src/oversight/inbox.rs`, `rust/plangraph-cli/src/evidence/front_matter.rs`).
- One investigation row keyed by project and stable attempt ID. Store cell, frozen policy version, start time from Keeper, originating run ID and model family from the authenticated run principal, and one eligibility boolean plus reason code and denominator witness. Implement `plangraph oversight investigation start` in the new `oversight::investigation::start` entry point. The future RT-OVERSIGHT-IMPROVE-LOOP calls it immediately before its existing attempt dispatch. Its version-one JSON input is `project` (Keeper project slug), `attempt_id` (stable opaque string), `cell` (object with nonempty `area`, `measure`, `cohort` strings), `policy_version` (nonempty string), and `denominator` (nullable object with `dataset_revision`, `attempt_row_id` and `measure` strings and `observed_at` UTC timestamp). The request also contains `eligibility` with boolean `counts` and enum `reason` (`eligible`, `missing_denominator`, `out_of_scope`, `duplicate_cohort_attempt`). Keeper validates against the deployed policy revision and the pinned denominator dataset witness. Missing measured inputs are ineligible with reason `missing_denominator`. Same-input replay returns the original row and a changed payload conflicts. Put `link` between dispatch and reporting, `finish --abandoned` at loop cancellation, and `record-verdict` at independent reader and evaluator completion. No improve-loop dispatcher exists in `oversight/mod.rs` at the base.
- A terminal outcome is improved, no effect, worse, inconclusive or abandoned. Abandoned is restricted to the originating run or a separately authorized operator recovery principal with a typed reason. For other outcomes require an immutable row in the new Keeper `investigation_verdicts` table. The Rust `investigation-record-verdict` handler accepts investigation ID, outcome, certainty and evidence reference, and stores a minted verdict ID, authenticated actor/run ID, normalized family, source kind, build for evaluator records and Keeper timestamp. A reader must authenticate as a run-scoped `reviewer`, have an independently assigned reader run for that investigation, have a distinct known family, and cite a linked evidence article revision. Store the router-approved reader assignment keyed by investigation and run in the same native migration. Do not infer verdict authority from the process-reader promotion code. For an installed evaluator, use an unscoped `system` principal whose exact name matches the project's configured evaluator name. The root- or Keeper-owned evaluator configuration maps project to principal name, approved build revision and protected evaluator executable. At startup the installed launcher loads this map and verifies that its evaluator release receipt names the same executable and build revision. The verdict originates in that installed evaluator path, which supplies the verified revision from the local release receipt. Refuse an absent, stale or mismatching build, and do not accept a build from an HTTP request. Keep the evaluator's service access file outside the loop account. Finishing consumes the stored verdict ID and checks its immutable evidence and authority binding again. Store certainty in the verdict's versioned enum (low, medium, high) and its supporting evidence reference. Missing or unverifiable authority leaves the row open (`src/plangraph/keeper/auth.py::RunPrincipal`, `src/plangraph/keeper/auth.py::authenticate`).

## State and ownership

Keeper owns the sole persisted row. Start it before launching work with an idempotency key stable across retries of the same logical attempt. Link items and evidence article revisions using a separate relation unique by target and ID. Write original links while open. A later authorized reference to a terminal investigation may create a link without rewriting its outcome row. Terminal transition is a locked compare-and-set on the row. Store authenticated actor, verdict identity, time and certainty in the same transaction. Matching terminal replay returns the original result. A conflicting terminal payload is refused. A crash leaves a valid open row; the loop may abandon it or an independent evaluator may finish it. Existing articles without a known ID are readable and remain unlinked (`src/plangraph/keeper/store_support.py::_append`, `rust/plangraph-cli/src/evidence/front_matter.rs`).

## Call paths

Use the card’s 1m window so the migration and HTTP source inputs fit alongside the write-set files.

### HTTP route registration

Run the installer in `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::serve` before calling `src/plangraph/keeper/daemon.py::run`. The new Rust `python/investigation_routes.rs` owns the registration. The stock `src/plangraph/keeper/api.py::make_server` starts the reaper, so install before the server is constructed. Leave the rank store factory and the late merge-refresh ready callback at their existing owners.

Extend the live `api._READ_VERBS` set with `investigation-show` and the live `api._WRITE_VERBS` set with `investigation-start`, `investigation-link`, `investigation-finish` and `investigation-record-verdict`. Bind those four writes in `api.ROLE_CHECKED_VERBS` using its existing `(store, principal, body, need)` contract. Install a Rust-backed descriptor on `src/plangraph/keeper/api.py::KeeperHandler::_read` that captures the existing descriptor and delegates other verbs with the unchanged `store` keyword argument. For `GET /v1/investigation-show`, use the authenticated principal and the validated `project` and `id` query fields and return the normal JSON tuple. The Rust CLI uses these HTTP routes. Preflight collisions and publish the route sets and callbacks together. A missing or conflicting binding refuses startup.

Replace the module binding `src/plangraph/keeper/api_routes.py::RUN_VERBS` with its existing frozen set union exactly those five investigation verbs. Keep `api_routes.run_gate` and its host, sweep and phase-worker restrictions in the request path. Validate project, role and investigation authority in the native handlers from the server principal. Leave the stock allowlist, authentication, body parsing, locked dispatch, error mapping and receipt handling in `src/plangraph/keeper/api.py::KeeperHandler::_handle`. Unregistered routes still return 404. Known routes used with the other method still return 405. A scoped credential with no authority over the investigation still receives 403.

### Migration and protected restart

The installed command is `plangraph keeper-policy migrate-native --config CONFIG --dsn-file FILE [--dry-run]`. Require both paths on either branch. Resolve the same interpreter as the installed Keeper launcher, including its configured override. Load the PostgreSQL schema from the configuration. Call the unchanged `src/plangraph/keeper/cli_admin.py::_migration_dsn` through the embedded interpreter on both dry-run and apply. It checks the opened file is regular, non-symlink, owned by the effective caller and mode 0600, and validates bounded UTF-8 and PostgreSQL format. The dry-run exits after validation, without opening a database connection or writing state. Apply revalidates the file and opens the separate migration connection using only that DSN through `src/plangraph/keeper/db_pg.py::_connect`. Never substitute the runtime connection or expose the DSN value in arguments, logs or result data. All refusals are nonzero and occur before the restart request.

Keep one implementation of baseline DDL. On the migration connection, delegate the entire frozen baseline phase to `src/plangraph/keeper/db_pg.py::migrate`. It already owns the advisory lock, schema bootstrap, Python steps, presence-based additions and their ledger entries. It commits its own transaction. The Rust registry owns only native steps. After baseline succeeds, start a separate transaction in Rust, acquire the same schema advisory lock, verify the baseline is complete and the full installed ledger agrees with the combined registry, then run only pending native steps and insert their ledger rows in that transaction. Reject unknown higher versions, gaps, duplicate or mismatched rows. Roll back native writes on failure. An interrupted upgrade can leave the baseline committed. A retry reuses the baseline migrator and applies the remaining native steps. The installed daemon refuses to start until the combined version is present. The migration phases supersede the earlier proposal to reimplement baseline DDL in Rust.

Route `plangraph keeper-restart` in `rust/plangraph-cli/src/keeper_restart.rs` through the verified unit-bound candidate and the existing unit environment. Use the same path and flags for the native dry-run and apply, then run `plangraph keeper-policy check-native-schema --config CONFIG` with the runtime role and without the migration file. That command reads the combined ledger without DDL. Preserve protected checkout, config and restart gates. `serve-merge-refresh` uses the same readback before calling the stock daemon. A failed preflight, migration or runtime schema check leaves the prior deployment serving. Keep combined registry readback in `rust/plangraph-cli/src/land/keeper_schema.rs` for the existing protected schema decision.

### Managed initialization and legacy compatibility

For a fresh managed schema, run the native migration with the owner DSN first, then use the established identity enrollment in `src/plangraph/keeper/cli_admin.py::_cmd_init` if a router principal is needed. Use the authorized initialization connection for enrollment and keep the live runtime connection limited. Its baseline replay is idempotent and must preserve the native ledger. Direct legacy `pg admin migrate` and `open_db(create=True)` remain valid for baseline-only clients or disposable fixtures. The installed native service needs the combined schema and does not start from one of those commands alone. State this distinction in `docs/keeper-postgres.md`, `docs/keeper-operations.md`, `docs/RUNBOOK.md` and `docs/adr-exec-ownership.md`.

Switch `tools/devstack.sh`’s existing Keeper command to the native migration and service entry points. Use its existing local development connection to populate a short-lived caller-owned 0600 DSN file, delete it on success or refusal, and invoke the installed native launcher with the generated config and private cursor state. Keep the existing config generator and tracked Python source unchanged. Update the dependent drill instructions in `tools/pg-drill-local.sh` and the mapped devstack guidance in `CONTRIBUTING.md`. Diagnose a missing native binary before attempting migration. Fresh and upgraded fixtures must prove the same native version is available when serving begins.

This item owns first-landing documentation coverage for the native migration registry and its other new Rust paths. Ship each canonical `docs-map.d/<fragment>.map` rule in the tree with its new source, using the existing Oversight glob for `oversight/investigation.rs`. Update the mapped Keeper operations, host tools and landing-train docs. The registry must have its active rule before ITEM-CATEGORY-RANKED extends it. The tree budgets are maximum net added lines per implementation path, with zero base lines for a new file.

## Reuse

Add the call to the existing loop's attempt start and outcome boundaries, keeping its chosen cell and policy inputs. Preserve the current evidence article parser and link to its canonical revision. Supply authenticated show/list rows for later surface and metrics items.

## Tests

| Test ID | File | File status |
| --- | --- | --- |
| `investigation_start_and_links_count_one_attempt` | `rust/plangraph-cli/tests/keeper_investigation.rs` | new |
| `investigation_terminal_refuses_origin_same_family_and_untrusted_evaluator` | `rust/plangraph-cli/tests/keeper_investigation.rs` | new |
| `investigation_terminal_is_immutable_under_concurrent_finishes` | `rust/plangraph-cli/tests/keeper_investigation.rs` | new |
| `investigation_routes_preserve_http_admission` | `rust/plangraph-cli/tests/keeper_investigation.rs` | new |
| `native_migration_dry_run_validates_dsn_without_connecting` | `rust/plangraph-cli/tests/keeper_native_migrations.rs` | new |
| `native_migration_refuses_unsafe_or_missing_dsn_file` | `rust/plangraph-cli/tests/keeper_native_migrations.rs` | new |
| `native_migration_resumes_after_failed_native_phase` | `rust/plangraph-cli/tests/keeper_native_migrations.rs` | new |
| `keeper_restart_checks_the_candidate_schema_before_requesting_restart` | `rust/plangraph-cli/tests/cli.rs` | changed |

- `investigation_start_and_links_count_one_attempt` drives real service requests against migrated storage with a zero-article attempt, several link targets, exact retry and conflicting retry.
- `investigation_terminal_refuses_origin_same_family_and_untrusted_evaluator` drives valid and invalid principal types, a stale build, an unrelated reader verdict, valid independent outcomes and originating-run abandonment.
- `investigation_terminal_is_immutable_under_concurrent_finishes` races two verdicts over separate clients and verifies stable readback and untouched eligibility and start fields. Verify old schema upgrade and restart/replay through the installed launcher.

- `investigation_routes_preserve_http_admission` starts the installed daemon and verifies unknown verb 404, wrong method 405, unauthorized known verb 403 and successful authorized paths. Assert failed requests create no row.
- `native_migration_dry_run_validates_dsn_without_connecting` runs the real dry-run against a valid migration file while PostgreSQL is unavailable and proves success with no connection or writes.
- `native_migration_refuses_unsafe_or_missing_dsn_file` exercises missing, malformed, unsafe-mode, symlink and wrong-owner files where the fixture supports alternate ownership. Assert refusal uses neither a runtime fallback nor a database connection, and emits no DSN value.
- `native_migration_resumes_after_failed_native_phase` drives fresh and baseline-only fixtures, a failed native step and retry. Assert the baseline commit remains, native writes roll back completely, serving refuses until the full upgrade, and repeat migrate or baseline replay preserves the native ledger.
- Extend `keeper_restart_checks_the_candidate_schema_before_requesting_restart` with the native unit and exact dry-run, apply and runtime-check argv. Verify migration-file or readback refusal prevents restart. Preserve its existing legacy unit coverage.

## Non-goals

Publishing the surface table, process metrics or next-target selection, imputing historical investigations, changing the eligibility denominator or duplicating the improvement loop.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_investigation --test keeper_native_migrations && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test cli keeper_restart_checks_the_candidate_schema_before_requesting_restart` with the standard disposable Postgres fixture. Confirm the named tests are selected and run the native changelog/docs gate on the same head as the new registry and rules. Require actual migration, same-path auth refusal and concurrent terminal tests. Obtain the protected migration/restart approval and record the readback before enabling the loop in production.

## Review r1 muse

SOURCE and STATE. The direct authority is a new immutable verdict record, with explicit reader assignment and server-side evaluator identity and release checks. PATH. The loop hooks and version-one start fields are named. STATE. Both fresh and upgraded databases follow one baseline-first migration runner and deployment version check.
