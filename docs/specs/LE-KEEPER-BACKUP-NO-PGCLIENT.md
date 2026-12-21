# LE-KEEPER-BACKUP-NO-PGCLIENT

- plan_source. Batch sb5, pipeline-plan-1100 order, 2026-12-21 at 10:33 UTC. Keeper item `plangraph:LE-KEEPER-BACKUP-NO-PGCLIENT` in the supplied order.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 9ac4e0f07b1f10195c61cf2da99f2c6ca373fb98e2bcce3fb8860bfe315e4095
- tree SHA-256. 3cc85ac01a29ba24775c9f70643d8235491d59c073faf4def80d335572b3cfdb
- evidence_after_deploy. Record the F4 deploy-plan output on the selected target before the credential placement step. Include the declared client context and its major-version requirement.

Implementation follows D-7207. The D-7358 valve allows at most ten changed Python lines per pull request and applies only to an approved merge blocker. Any remaining compatibility handoff needs the applicable authorization before implementation.

## Objective

Make host install dry runs block deployment on a missing or too-old PostgreSQL dump client before credential placement.

## Decision sources

D-6732 provides a PostgreSQL 17 example. `deploy/manifest.toml:200–204` declares the backup family and its environment. Its current tracked `pg-keeper-backup` runs the tools in a container (`rust/pg-keeper-backup/src/docker.rs::run_args`), so establish which runtime actually invokes the tool for F4. The required version comes from an authorized server-version query when the family's environment is present or a reviewed declared minimum before credentials exist.

## State and ownership

Treat tool discovery and version checks as bounded, read-only prerequisites. Inspect the same invocation context the manifest declares. Check tool presence or version before loading the family's connection settings. When authorized settings already exist, get `SHOW server_version_num` and compare major versions without printing the address or credentials. Report a safe blocking reason for unreadable tools, unknown server version where required, and timeouts. Permit neither READY nor key placement if a prerequisite is still missing or the server comparison is unresolved.

## Call paths

`rust/plangraph-cli/src/land/deploy_host.rs::Step::check` (the target read-only check) calls `deploy_host_check.rs::check_unit`. `deploy_probe.rs::parse_findings` and `deploy.rs` carry typed findings into the plan. Support the exact `MISSING tool:pg_dump>=17` line via this shared protocol and preserve generic findings.

## Reuse

Reuse the manifest family, existing environment file reader and findings output path. Reuse the deploy transport and checked execution boundary. Select a trusted PostgreSQL client for the authorized version query using the same approved runtime plan.

## Tests

`keeper_backup_missing_or_old_pg_dump_blocks_dry_run` exercises absent, PostgreSQL 16 versus server 17 and matching/newer tool cases via the actual binary. `deploy_plan_shows_client_requirement_before_credentials` asserts the blocking line and absence of READY. Test no credentials present, unknown server version, a container-backed family, and sanitized command and output with a synthetic value.

## Non-goals

Keep this a read-only deploy preflight. Preserve auth, target selection, generic findings and the backup tool's separate dump and restore behavior.

## Acceptance

Run the card checks. Verify the two negative cases produce `MISSING tool:pg_dump>=17` and the successful case only passes when the declared tool context is ready. Capture the F4 plan evidence from the header.

## Open questions

- Which client does F4 require on this deployment? Default proposed: confirm the intended family transport and check the executable used by that transport, including a declared host pg_dump minimum for direct execution. Option: if container-only use is approved for F4, check the bundled tools and container runtime, and explicitly amend the host-client done criterion.
- How is the server major known before the connection file exists? Default proposed: keep a reviewed per-family minimum in the deployment manifest and verify the actual server major once the existing environment is authorized. Option: use an already-authorized read-only inventory probe before placement. Never assume the client is compatible on an unknown version.
- Should this preflight require pg_restore as well for a verify-enabled timer? Default proposed: check pg_dump and pg_restore in the same context where the verify command invokes both. Option: keep this item's public finding scoped to pg_dump and track restore-tool readiness separately.
