# RUN-RECORD-RETENTION

- plan_source. Supplied sb3 order from pipeline-plan-1100 via attended-impl-1101 on 2026-12-21 at 10.33 UTC. SHA-256 18bb13d436084549826f190d9d633d31409723699a8813f2c0103dbd04230533 identifies the supplied order locator, key and item title.
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 9710cb9cb9966cf486ab5dd3ff7e9b8258410304425a2217f4f99da6f2631f5f
- tree SHA-256. 2bbb9ecb6e26859a62937398ee5f8a8d7e472638c5adbf708a881e32aee8c074
- evidence_after_deploy. Record a dry-run inventory, a bounded approved automatic pass on an enrolled host, archive readback, Keeper projection comparison and bytes moved or reclaimed, with a second pass showing idempotence.

## Objective

Archive settled spawner run records after 30 days in the existing scheduled reaper and keep a compact record readable through the Keeper's current interface.

## Decision sources

- Use a recorded terminal end time strictly older than 30 days and authoritative local settlement. In pg-worker-core, call `sweep_runs.rs::finished`, whose ownership predicate uses `run/record.rs::is_terminal_status` through `releases_ownership`. Retain records with live processes, unresolved ownership, pending notifications or active replay. Recheck under `reap_run_dirs.rs::lock_writer`. Directory mtime supplies no eligibility evidence.
- Inventory every consumer of record fields before choosing the compact allowlist. Keep the existing record path, run identity, host, terminal status and timestamps, plus any fields needed for ownership and required downstream projections. `src/plangraph/fleet_snapshot.py::FleetProjection` reads `run_id`, `host` and `status`. Retain full `result` readback by verified hydration if the compact fields cannot satisfy it. Preserve concurrently consumed ledgers, verdicts, delivery markers and review evidence until their readers have an approved archive contract.
- Open question. Where may the full private archive live? Default option is a configured archive root on separate approved storage, with the current state volume receiving only the compact digest after verified archive publication. The other option is an approved same-volume compressed archive, with measured positive savings and enough staging headroom. If unavailable, report and keep the source. Any broader deletion or age-out needs its own authority.
- The approval-gated run-directory path already quarantines and deletes eligible directories after its own seven-day check (`reap_run_dirs.rs::report` and `inspect`). On hosts enrolled for archival, that path must defer the managed records to the retention owner and protect published digests, including inspection under the writer lock. Check any directories already quarantined and preserve the existing owned recovery path. Keep worktree cleanup independent of retention.
- Open question. Which artifacts account for the measured bytes? Default option is to archive full record JSON first and itemize other payloads during dry-run. The other option is to extend the same archive transaction to explicitly authorized per-run heavy artifacts after naming all their readers and extending the card. Preserve them until scope is ratified. Do not report moved bytes as freed if they remain in the active volume.

## State and ownership

The current scheduled reaper is the sole archiving owner. Serialize with the existing writer/run protection and recheck revision, filesystem type and settlement immediately before replacement. Keep archive bytes private, durable and verified by size and content digest. Bind the compact record to run ID, archive format/version and verified content. Publish archive before atomically replacing original record via `record_io::atomic_write_private_in_existing_dir`. Interrupted publication leaves source readable or a verified archive that a rerun can reuse. Conflicting archive or changed source is a refusal. No symlink traversal or inferred ownership. A preview reports eligibility, skipped reasons and estimated bytes without changing state. Bound each tick and record examined, archived, deferred and bytes.

## Call paths

- E1. The existing `pg-worktree-sweep.timer` and service invoke the Rust maintenance command (`deploy/systemd/pg-worktree-sweep.service`, `pg-worktree-sweep.rs::run`). Extend that scheduled path. Its independent report and approval modes must not mutate state while reporting.
- E2. Keeper fleet snapshot reads the existing `runs/<id>/record.json` through `RunRecordCache.read` and `FleetProjection.load`. Native result and ownership readers reach `records.rs::read_record` and `records_inventory.rs::checked_runs`. Keep the compact record compatible with `records_inventory.rs::idle_for_restart` and `run_owner_client.rs::settled` on that consumer side.

## Reuse

Extend the existing scheduled cleanup and reaper. Reuse `reap_run_dirs` guarded discovery, private atomic writes, existing settlement and current record-reader entry points. Keep the Keeper projection working from original and compact records without Python changes. Prove accepted historical outputs and cleanup eligibility remain stable with mixed vintages.

## Tests

- X1. E1, changed. cargo target run_record_retention::scheduled_run_retention_keeps_unsettled_and_archives_only_old_terminal_records. Asserts B1's result that the existing sweep entry previews and archives selected aged runs, keeps busy, pending, unknown and boundary rows, and retries safely across an interrupted archive/replace sequence. Add this regression in the new integration target at `rust/worker-core/tests/run_record_retention.rs`.
- X2. E2, changed. cargo target pg-spawnd::runs::record_tests::archived_run_record_preserves_projection_and_result. Asserts B2's result that the compact record parses in the existing Keeper shape and Rust readers return matching historical result and terminal ownership, while a damaged archive is refused.

## Non-goals

No second cleaner, new timer, generic transcript deletion, or pruning of archives and digests.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The scheduled reaper archives only eligible terminal records once and leaves all unresolved records readable. | X1 |
| B2 | E2 | The retained digest preserves Keeper and native reader contracts. | X2 |
| S1 | E1 E2 | One authorized scheduled pass provides verified archive, Keeper readback and measured storage change. | judged: requires an approved host archive path / pre/post bytes and successful second readback / private sweep and reader receipts |

Run the card's check command. Record the live acceptance rows through the authorized rollout owner.
