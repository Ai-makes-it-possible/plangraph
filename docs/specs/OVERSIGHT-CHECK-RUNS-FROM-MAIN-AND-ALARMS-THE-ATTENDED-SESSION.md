# OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION

plan_source: supplied keeper digest for plangraph:OVERSIGHT-CHECK-RUNS-FROM-MAIN-AND-ALARMS-THE-ATTENDED-SESSION
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 062cfe811ce0eef993863546cca68f660867614b5b743fda128ce2afbd93b591
tree SHA-256: 491617f203ebcb2c24b153e511bffe17c9c93be0bf10ebe5d03271139a22e9c8
evidence_after_deploy: Attach enabled/active timer and last-run journal, the installed ExecStart and digest, plus both inbox deliveries from an induced test finding.

## Objective

Run the half-hour Keeper digest from the installed Rust release and deliver findings and timer-health failures to the attended session and routing.

## Decision sources

`deploy/systemd/plangraph-oversight-check.service:8` still uses Python and a fixed checkout even though `deploy/manifest.toml:275` registers the unit. The 30-minute timer is already tracked. D-7207 requires porting the active digest writer. The independent Rust replacement for the old idle watcher is `oversight/checks/units/oversight.rs::oversight_health` under `pg-oversight`; the `oversight.unit` check is already routed to both required roles. Use that second watcher and the existing role-scoped deploy-manifest installer, with the host's configured Keeper database and repository registry.

## State and ownership

Connect only to PostgreSQL and reject any other configured backend using the precedence in `src/plangraph/keeper/db.py::select_backend`. Use `dsn` from the selected config then `PG_DSN`, and `pg_schema` from config then `PG_SCHEMA` then `db_pg.py::derive_schema` (prefix `k_` plus the first 20 hex characters of SHA-1 over the resolved `db` path encoded as UTF-8). Validate the config file mode and shape as in `config.py::load_config`. Resolve a relative `db` against the config directory (`config.py::Config._resolve`). Match the schema validation in `db_pg.py::check_schema`, set `search_path` to the single quoted Keeper schema, and require its installed schema version using `db_pg.py::open_pg` as the contract. The unit does not initialize or migrate data. Keep DSN values in config or environment and out of argv and logs.

The installed command owns digest and alarm writes. Preserve the sorted ASCII JSON/hash contract, atomic digest pair and legacy files from `cli_oversight.py::write_digest`. Use one PostgreSQL transaction for `projector_alarms` reconciliation, with the same per-schema advisory transaction lock as `db_pg.py::PgConnection._control` uses for `BEGIN IMMEDIATE`. Preserve open row IDs and raise ages, refresh changed details and retain failed or skipped rule alarms. For an ordinary pass write urgent inbox findings under Reading check ID `keeper.digest` with `probe = None`, subject `<rule>/<kind>/<item-key>` using the finding's `key` field (also for non-item findings), and dedup `<check>:<host>:<subject>`. Set period to 1,800 seconds, `clear_after = 1` and recipients `attended-impl` and `routing`. Commit new transitions to the `Store` before calling `oversight/collect.rs::notify_transitions` and `collect::push` as in `oversight/mod.rs::command`. An incomplete pass can publish positive signals with `observe_with_coverage(..., false)` and preserves absent inbox findings until the next complete pass. `--no-alarms` writes the digest only. A retry reconciles identical findings after a partial publish. Failures are visible to the independent `oversight.unit` check.

## Call paths

The service invokes the installed `plangraph oversight keeper-digest --config PATH --out-dir DIR` from any working directory, supplying the same Keeper config and digest output locations as the existing unit. The native digest accepts optional `--no-alarms`. The audit form is `plangraph oversight keeper-digest --config PATH --out-dir DIR --audit --router-log FILE --cursor FILE` and leaves the digest and alarms untouched. For the legacy `keeper oversight-check` and `keeper oversight-audit` parser, delete the old function body and use a single forwarding call using the existing `subprocess` import. Build argv in that call from `session.config_path` (already resolves CLI `--config` or `PG_CONFIG` in `cli_verbs.py::Session.__init__`), parsed `out_dir`, `no_alarms`, `audit`, `router_log` and `cursor`. Return the subprocess exit status, preserve inherited environment and streams, and supply only the config path in argv. If the session has no path, omit `--config` and return the native refusal for missing configuration. The native parser also accepts `PG_CONFIG` as the fallback. Port R1 through R8, preserve the original audit output and cursor advance order, and retain file compatibility. Install the Keeper unit family through `plangraph land-train deploy-host --op install --unit plangraph-oversight-check.service --repo CHECKOUT --rev SHA` (`rust/plangraph-cli/src/land/deploy_host.rs::Step::install`). This installer enables the manifest's timer. Verify the first service invocation and use the existing rollout restore path on failure.

## Reuse

Use the existing PostgreSQL client and scoped transaction pattern in `rust/plangraph-cli/src/keeper_commit_map/storage.rs::connect` and `::prepare`. Keep Keeper configuration, search-path and advisory-write semantics from `src/plangraph/keeper/config.py`, `db.py` and `db_pg.py`. Reuse the `oversight::inbox` store and `collect::notify_transitions`/`collect::push`, bounded host commands and deploy manifest unit selection. Port the parity cases before deleting their Python versions. The existing `oversight.unit` watcher reads timer enablement and service failure independently.

## Tests

`keeper_digest_uses_installed_command_from_unrelated_directory` checks the manifest unit and exercises both native and legacy argv with a relative `db` config field, explicit `--config` and `PG_CONFIG`. `keeper_digest_uses_only_the_configured_postgres_schema` drives an isolated PostgreSQL cluster with an explicit config schema, environment fallback, and the derived-name case. Assert config DSN precedence, no reads from a decoy schema on `search_path`, and refusal on retired backend, missing schema or old migration. `keeper_digest_preserves_pair_and_audit_contract` verifies exact bytes, digest and cursor retry. `keeper_digest_keeps_unobserved_alarms_and_routes_new_findings` verifies stable alarm rows, transaction rollback, coverage and recovery, `--no-alarms` and one `keeper.digest` urgent transition per subject in both recipient views. `keeper_digest_timer_health_reaches_both_roles_while_digest_is_down` verifies the independent `oversight.unit` path on a disabled timer and failed service. Carry the R1-R8 and audit case matrices into Rust.

## Non-goals

Changing the operational landing and writer checks, Keeper oversight write grants or the audit's router-row rules.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test oversight_keeper_digest`. On the authorized Keeper host, verify the installed timer shows its next half-hour run and starts after reboot. Run it once from the installed release, then demonstrate a controlled disabled/failed unit fixture reaching both inboxes while the digest is down.
