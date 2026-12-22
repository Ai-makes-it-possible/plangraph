# LE-KEEPER-BACKUP-NO-PGCLIENT

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-BACKUP-NO-PGCLIENT` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 7543b1e3b0d1a112945391666a82d340b868969f710b3be9c7b674bc4a83cc98
- tree SHA-256. b0e400cf8e6df60422c8c5eae1fbd83644d1b215eb92fcc1fc190b5c1f8fd7c2
- evidence_after_deploy. Record the F4 deploy-plan output on the selected target before the credential placement step. Include the declared client context and its major-version requirement.

Implementation follows D-7207. Put new behavior in Rust and retire redundant Python by deletion after its supported callers switch.

## Objective

Make host install dry runs block deployment on a missing or too-old PostgreSQL dump client before credential placement.

## Decision sources

D-6732 provides a PostgreSQL 17 example. `deploy/manifest.toml:200–204` declares the backup family and its environment. Its current tracked `pg-keeper-backup` runs the tools in a container (`rust/pg-keeper-backup/src/docker.rs::run_args`), so establish which runtime actually invokes the tool for F4. The required version comes from an authorized server-version query when the family's environment is present or a reviewed declared minimum before credentials exist.

## State and ownership

Treat tool discovery and version checks as bounded, read-only prerequisites. Inspect the same invocation context the manifest declares. Check tool presence or version before loading the family's connection settings. When authorized settings already exist, get `SHOW server_version_num` and compare major versions without printing the address or credentials. Report a safe blocking reason for unreadable tools, unknown server version where required, and timeouts. Permit neither READY nor key placement if a prerequisite is still missing or the server comparison is unresolved.

## Call paths

`rust/plangraph-cli/src/land/deploy_host.rs::Step::check` (the target read-only check) calls `rust/plangraph-cli/src/land/deploy_host_check.rs::check_unit`. `rust/plangraph-cli/src/land/deploy_probe.rs::parse_findings` and `deploy.rs` carry typed findings into the plan. Keep the existing three-token `MISSING KIND NAME` grammar for binary, file, env and path. Add the two-token form `MISSING tool:NAME` for this new kind. The host formatter emits exactly `MISSING tool:pg_dump>=17`; the shared parser strips `tool:` into `Finding { kind: "tool", name: "pg_dump>=17" }` and rejects missing names, unknown prefixes and extra fields. Deploy-plan renders the same blocking requirement from that typed result before requesting the connection profile (`rust/plangraph-cli/src/land/deploy_host_check.rs:20–25`, `rust/plangraph-cli/src/land/deploy_probe.rs:24–42`, `rust/plangraph-cli/src/land/deploy.rs:316`).

## Reuse

Reuse the manifest family, existing environment file reader and findings output path. Reuse the deploy transport and checked execution boundary. Select a trusted PostgreSQL client for the authorized version query using the same approved runtime plan. Keep the manifest module within 400 lines by moving its unit-family definition to the declared child module. Keep deploy host and plan modules within the limit by putting the tool probe and its output formatting in the new helper and keeping their call sites small. Split the new host-check test cases into their own integration target.

## Tests

`keeper_backup_missing_or_old_pg_dump_blocks_dry_run` exercises absent, PostgreSQL 16 versus server 17 and matching/newer tool cases via the actual binary. `deploy_plan_shows_tool_before_key_placement` asserts the blocking line and absence of READY. Add a formatter/parser round trip, three-token legacy controls and malformed two-token forms. Test a missing connection profile, unknown server version and a container-backed family. Use a synthetic connection value to check command and output redaction.

`postgres_tool_finding_round_trips` covers the formatter, shared parser and malformed forms.

| ID | Rust test | File | Tree status |
| --- | --- | --- | --- |
| X1 | `keeper_backup_missing_or_old_pg_dump_blocks_dry_run` | `rust/plangraph-cli/tests/deploy_pg_client.rs` | new |
| X2 | `deploy_plan_shows_tool_before_key_placement` | `rust/plangraph-cli/src/land/deploy_tests.rs` | changed |
| X3 | `postgres_tool_finding_round_trips` | `rust/plangraph-cli/tests/deploy_pg_client.rs` | new |

## Non-goals

Keep this a read-only deploy preflight. Preserve auth, target selection, generic findings and the backup tool's separate dump and restore behavior.

## Acceptance

Run the card checks. Verify the two negative cases produce `MISSING tool:pg_dump>=17` and the successful case only passes when the declared tool context is ready. Capture the F4 plan evidence from the header.

Resolve each `docs-map.d/<...-fragment>.map` placeholder to the filename derived from its exact source path before implementation. The matching tree row supplies the source and destination (`CONTRIBUTING.md:517`).

## Open questions

- Which client does F4 require on this deployment? Default proposed: confirm the intended family transport and check the executable used by that transport, including a declared host pg_dump minimum for direct execution. Option: if container-only use is approved for F4, check the bundled tools and container runtime, and explicitly amend the host-client done criterion.
- How is the server major known before the connection file exists? Default proposed: keep a reviewed per-family minimum in the deployment manifest and verify the actual server major once the existing environment is authorized. Option: use an already-authorized read-only inventory probe before placement. Never assume the client is compatible on an unknown version.
- Should this preflight require pg_restore as well for a verify-enabled timer? Default proposed: check pg_dump and pg_restore in the same context where the verify command invokes both. Option: keep this item's public finding scoped to pg_dump and track restore-tool readiness separately.
