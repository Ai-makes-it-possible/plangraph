# SPAWNER-REAP-DEAD-RUNNING-RECORDS

- plan_source. sb1 item contract from the attended batch order, Batch 7 and the LE-RUN-RECORD-PID-RECONCILE acceptance amendment. SHA-256 26e933174cf4bafa65df85c6f7564f6cbfd3a2e696ad11cd235226ed60cd5a86
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 55c30e5f345d00a1e38131321560feaa69e5831eae0ba01d27d8571f5c9a779f
- tree SHA-256. 7cce181ac23b2f4e055492f67f2a91779d35451413e13a7caf181f9272ae8bcc
- evidence_after_deploy. Record before and after owner reads for a proven dead run and a living run; collect a non-writer ACCEPT.

## Objective

Settle dead running records through owner reconciliation on ps, reap and status reads.

## Decision sources

The source digest covers this UTF-8 contract locator, without a trailing newline.

> SPAWNER-REAP-DEAD-RUNNING-RECORDS — Settle dead running records through owner reconciliation on ps, reap and status reads. Batch 7 and the LE-RUN-RECORD-PID-RECONCILE acceptance amendment

- D1. Main already calls `rust/pg-spawnd/src/reconcile_supervisors.rs::refresh` but publishes `failed/orphaned` for a proven dead supervisor without an exit result. Reap the case with both supervisor and child identities proven gone to `stalled`, `reason: dead_pid` and an end time. Preserve a real terminal result and other fields.
- D2. For status reads, use the owner record and current PID identity and live-log age, including when ps has never been called. A proven owner PID gone with no verified live descendant or fresh owner progress reads `exited` with `reason: pid_gone`. Keep the status projection consistent with wait terminal semantics (`rust/pg-spawnd/src/run_owner_client.rs::settled`). Identify `exited` as a compatibility projection while the durable record uses the reap outcome.
- D3. Treat a replaced PID as gone only after comparing recorded start identity. Stale log by itself, ambiguous PID evidence, external owner, remote mirror, retained survivors or a still-live child supply no permission to rewrite. Preserve the existing detached-supervisor outcome for records outside the new two-PID proof (`rust/pg-spawnd/src/records_reap.rs::eligible`).

## State and ownership

Only the owning host reconciles. Re-read under the existing record lock and publish from the matching running generation through `rust/worker-core/src/run/lifecycle.rs::publish_recovered`. Concurrent terminal publication wins. A failed journal write leaves the last durable record; the next read retries. Never signal a process in this read path.

## Call paths

- E1. `rust/pg-spawnd/src/records_ps.rs::list` enters through `rust/pg-spawnd/src/records_inventory.rs::list_runs`; route explicit reap to the same owner reconciler.
- E2. `rust/pg-spawnd/src/run_query_cli.rs::execute` and `rust/pg-spawnd/src/tools.rs::dispatch` use one owner read with the status projection at the boundary. Result and wait read the durable owner record.

## Reuse

- R1. Reuse `rust/pg-spawnd/src/reconcile_supervisors.rs::gone` and the guarded read and lifecycle publisher. Use `rust/pg-spawnd/src/records.rs::read_local_record_at` for local snapshots and `rust/pg-spawnd/src/run_owner_client.rs` for remote ownership.

## Tests

- X1. E1, changed. cargo target reconcile_supervisors::dead_pid_ps_and_reap_only_settle_proven_owner. Asserts B1's persistent state checks.
- X2. E2, changed. cargo target reconcile_supervisors::dead_pid_status_first_reconciles_owner. Asserts B2's status and interleaving checks.

## Non-goals

- N1. Keep process killing, remote mirror mutation and unrelated reconciliation changes outside this slice.

## Open questions

- Should `exited/pid_gone` be a status projection or replace the stored state? Options are a status-only compatibility projection or two persistent terminal types keyed by proof. Default is one persisted `stalled/dead_pid` for the two-PID case and a status projection.
- What live-log age distinguishes stale progress on legacy rows? Options are the existing configured stall window or a separately approved age. Default is use the existing threshold where available and retain the conservative path when evidence is missing.

## Acceptance

Run the card's `check_cmd`. Each focused Cargo filter must execute its named tests.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Both dead identities become stalled/dead_pid with end time through ps and reap; live child, ambiguous identity and foreign owner controls remain untouched. | X1 |
| B2 | E2 | A status-first read rechecks identity/log age and displays exited/pid_gone immediately when proven; repeated status, ps and wait retain stable terminal behavior. | X2 |
