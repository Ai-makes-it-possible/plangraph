# DEPLOY-F4-KEEPER-BACKUP-BINARY

plan_source: supplied keeper digest, D-6658, and router rules 3.70 and 7.10
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: e6d9b10382e06bb921440342714b06f044a06e3d55a3cc47633e2e810c84f88b
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Keeper role only. Record binary and environment readback and verified backup before handing off the timer.

## Objective

Prove that the keeper host can install and verify its backup binary from main before enabling the backup timer.

## Decision sources

Use the `keeper` role in `deploy/manifest.toml:188` and the backup binary's optional release target in `rust/plangraph-cli/src/host_sync_plan.rs`. The original D-6658 dry run lacked binary, environment and placement proof. `docs/keeper-backup.md:28` and `deploy/systemd/pg-keeper-backup.service` define environment location, mode and command. Apply router rules 3.70 and 7.10 and the scheduled host-sync ruling D-7280 for deploy evidence.

## State and ownership

Host sync owns executable installation and revision readback. The designated key-placement session owns the populated environment file. It verifies presence, regular-file ownership and mode 0600 and reports only those facts. The template installer in `rust/plangraph-cli/src/host_sync_env.rs::install` can create a template. A template by itself leaves the environment prerequisite open.

## Call paths

Read the configured keeper role and verify its scheduled release cycle selected the existing backup opt-in for the main revision. Use `host-sync --check-release REPO HEAD --with-keeper-backup` on that role. Run the documented scratch backup and restore verification with approved credentials before timer activation. Report missing opt-in, wrong provenance, file metadata failure and unsuccessful verification as separate blockers. Hand the ready readback to KEEPER-BACKUP-TIMER for its separately authorized install.

## Reuse

Use `rust/plangraph-cli/src/host_sync_release/readback.rs`, `rust/pg-keeper-backup/tests/cli.rs` and `docs/keeper-backup.md:44`. Existing main code supplies release selection, readback and the backup command.

## Tests

Run the existing `pg-keeper-backup` Rust suite for command, permissions, redaction and unit fixtures. The missing acceptance evidence is live and fails if the prerequisites are absent.

## Non-goals

Binary or unit rewrites, credential publication, and enabling the timer are outside this prerequisite.

## Acceptance

On the keeper role record the source revision, installed release readback, sanitized environment metadata and first-run exit 0 with `verified=yes`. Write those checks in the JSON attachment named by KEEPER_BACKUP_EVIDENCE. Record the family dry run as READY only after all four checks pass.
