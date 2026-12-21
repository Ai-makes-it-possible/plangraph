# SPAWNER-REAP-DEAD-RUNNING-RECORDS

- plan_source. sb1 item contract from the attended batch order, Batch 7 and the LE-RUN-RECORD-PID-RECONCILE acceptance amendment. SHA-256 26e933174cf4bafa65df85c6f7564f6cbfd3a2e696ad11cd235226ed60cd5a86
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 08236cd16543bd6466d6e16cc88341ac9fb0c9da4db0d7bc4dcbc0020d594fd5
- tree SHA-256. 4b35c6f7fceaf46c404b599893a4f6eaac64b3b61783e48b85fec9cd6ff768d7
- evidence_after_deploy. Record before and after owner reads for a proven dead run and a living run; collect a non-writer ACCEPT.

## Objective

Settle dead running records through owner reconciliation on ps, reap and status reads.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-REAP-DEAD-RUNNING-RECORDS — Settle dead running records through owner reconciliation on ps, reap and status reads. Batch 7 and the LE-RUN-RECORD-PID-RECONCILE acceptance amendment

- D1. Main already calls `rust/pg-spawnd/src/reconcile_supervisors.rs::refresh` but publishes `failed/orphaned` for a proven dead supervisor without an exit result. Reap the case with both supervisor and child identities proven gone to `stalled`, `reason: dead_pid` and an end time. Preserve a real terminal result and other fields.
- D2. Reconcile against the owner and inspect current PID identity and live-log age on every status read. After proof of owner death and no live descendant or fresh progress, CLI status and the MCP run-id status receipt project `exited/pid_gone` with the durable numeric `ended`. Project only after the canonical record passes `run_owner_client::settled`. Wait and result consume the canonical row. The generic terminal predicate at `rust/worker-core/src/run/record.rs:91` does not accept `exited`.
- D3. Treat a replaced PID as gone only after comparing recorded start identity. Stale log by itself, ambiguous PID evidence, external owner, remote mirror, retained survivors or a still-live child supply no permission to rewrite. Preserve the existing detached-supervisor outcome for records outside the new two-PID proof (`rust/pg-spawnd/src/records_reap.rs::eligible`).

## State and ownership

Only the owning host reconciles. Re-read under the existing record lock and publish from the matching running generation through `rust/worker-core/src/run/lifecycle.rs::publish_recovered`. Concurrent terminal publication wins. A failed journal write leaves the last durable record; the next read retries. Never signal a process in this read path.

## Call paths

- E1. Exercise `plangraph-spawn ps` and the existing explicit reap command `pg-spawnd reconcile-supervisors [RUN_ID]` through `rust/pg-spawnd/src/lifecycle_cli.rs::reconcile_supervisors`. Both use the owner reconciler. Preserve the existing `--probe` output and use the same lifecycle publisher initialization for the explicit command.
- E2. Apply the status-only projection after canonical settlement at `rust/pg-spawnd/src/run_query_cli.rs::execute` and `rust/pg-spawnd/src/tools.rs::dispatch`. For remote reads use owner evidence without locally inspecting remote PIDs.

## Reuse

- R1. Use the existing proof inside the records module. The `rust/pg-spawnd/src/records.rs::supervisor_gone` wrapper exposes it to sibling modules. Reuse the guarded read and lifecycle publisher. Use `rust/pg-spawnd/src/records.rs::read_local_record_at` for local snapshots and `rust/pg-spawnd/src/run_owner_client.rs` for remote ownership.

Document the status-only projection in `docs/spawner-ps.md`, the durable reap transition in `docs/SPAWNER.md`, and the existing reconciliation command in `docs/operations/spawner-run-queries.md`. Link the command's `capabilities.toml` row to that section.

## Tests

- X1. E1, changed. cargo target reconcile_supervisors::dead_pid_ps_and_reap_only_settle_proven_owner. Asserts B1's persistent state checks. Test files: `rust/pg-spawnd/tests/reconcile_supervisors.rs` (changed).
- X2. E2, changed. cargo target reconcile_supervisors::dead_pid_status_first_reconciles_owner. Asserts B2's status and interleaving checks. Test files: `rust/pg-spawnd/tests/reconcile_supervisors.rs` (changed).

## Non-goals

- N1. Keep process killing, remote mirror mutation and unrelated reconciliation changes outside this slice.

## Open questions

- Should `exited/pid_gone` be a status projection or replace the stored state? Options are a status-only compatibility projection or two persistent terminal types keyed by proof. Default is one persisted `stalled/dead_pid` for the two-PID case and a status projection.
- What live-log age distinguishes stale progress on legacy rows? Options are the existing configured stall window or a separately approved age. Default is use the existing threshold where available and retain the conservative path when evidence is missing.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Both dead identities become stalled/dead_pid with end time through ps and reconcile-supervisors. Live child, ambiguous identity and foreign owner controls stay untouched. | X1 |
| B2 | E2 | A status-first read rechecks identity/log age and displays exited/pid_gone immediately when proven; repeated status, ps and wait retain stable terminal behavior. | X2 |
