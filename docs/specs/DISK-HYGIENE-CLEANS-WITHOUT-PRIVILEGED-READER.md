# Clean disks without the privileged process reader

plan_source: pipeline-plan-1092 and owner order D-7330
base commit: edf7ed7880b7fe48d74aabfe76f908bec73c66cd
card SHA-256: b9686b415a933571de198c8819a7178cceddae5121ea7a8498cbda4d23b218df
tree SHA-256: dae34a1205aa09f92aa3a743dcc314bbf2f5b1b80cf02a22e4f5f29e8f3eca6e
evidence_after_deploy: Observe an apply on a configured single-UID host with a retained live tree and positive reclaimed bytes.

## Objective

Reclaim idle worktrees and build output on Linux hosts whose work storage uses one agent UID when the privileged process reader is unavailable. D-7330 records repeated permission errors after the reader rejected the hygiene flag or returned a vanished-process error, with the work mount below 10% free. [rust/worker-core/src/disk_runtime_inventory.rs::resolve_hygiene]

## Decision sources

- The existing `PG_PROCESS_INVENTORY` setting accepts `own-user` for the disk-hygiene service on hosts that restrict use of its cleanup roots to the service UID. Linux can deny all path evidence for other UIDs, including system processes. This setting authorizes the use of the observable process evidence for those roots. Unset retains the conservative fallback. Explicit `reader` continues to require the helper. [rust/worker-core/src/disk_runtime.rs::reader_only; deploy/systemd/pg-disk-hygiene.service:6–11]
- Use complete direct or privileged inventory before falling back. In own-user mode, read UID fields from process status and retain cwd, open file and Cargo target references from every readable process. Missing access to a foreign process or one of its files leaves other readable references available, including a file descriptor when the cwd or namespace is denied. Missing required evidence for a live process with the invoking UID remains a refusal. Compare PID start time before and after each scan. [rust/worker-core/src/disk_runtime_inventory.rs::process_access; rust/worker-core/src/disk_runtime_inventory.rs::scan_pid]
- Pass all observed process references to the existing per-scope blocking function. A readable foreign cwd or open file under a candidate retains the candidate and reports `busy`. The existing pin, lease, run and path guards apply on discovery and before removal. [rust/worker-core/src/disk_hygiene.rs::HygieneInventory::blocking_reason; rust/worker-core/src/disk_hygiene_plan.rs::reclaim_with_final_protection]

## State and ownership

Reuse the PID snapshot, last-moment process refresh, and reader version. The fallback adds a process-local advisory that disk hygiene records in `skipped`. An own-user inventory that covers its configured scope can authorize cleanup. General process readers and callers with complete-inventory requirements keep the existing default behavior. Missing own-user evidence and pressure with zero progress remain errors. [rust/worker-core/src/bin/pg-disk-hygiene.rs::execute_with; rust/worker-core/src/disk_hygiene_plan.rs::HygieneReport::persist; rust/worker-core/src/disk_runtime_inventory.rs::read_hygiene_processes]

## Call paths

The Linux disk-hygiene binary selects the scope from its existing environment and invokes the shared scanner for discovery and final guards. The privileged helper continues to produce the complete snapshot from the same scanner. [rust/worker-core/src/bin/pg-disk-hygiene.rs::execute; rust/worker-core/src/disk_runtime_inventory.rs::hygiene_references_direct]

## Reuse

Use the existing path placement for deleted descriptors and mounted aliases, Cargo environment resolution, and `HygieneInventory::blocking_reason` for both inventory sources. [rust/worker-core/src/disk_runtime_inventory.rs::place; rust/worker-core/src/private_targets.rs::process_cargo_path]

## Tests

- `single_user_inventory_reclaims_idle_sibling` drives the normal reclaimer with the scoped proc fallback. A live fixture child supplies an actual same-UID cwd and Cargo target. Synthetic proc credentials and descriptor visibility represent a foreign UID, including an unreadable namespace and a readable file reference. The pass retains the busy trees, records their reasons and removes a stale accessible sibling.
- `single_user_inventory_keeps_denied_own_processes_fail_closed` proves an unreadable live process with the calling UID keeps the scope unverified. Existing fallback tests continue to exercise conservative inventory and a functioning privileged reader. [rust/worker-core/src/disk_runtime_fallback_tests.rs::reader_fault_retains_readable_foreign_paths_and_names_the_fault]

## Non-goals

The reader protocol, privileged installation, other reapers' settings, and deployment remain separate. [rust/worker-core/src/disk_runtime_inventory.rs::read_hygiene_processes; rust/worker-core/src/reaper/automatic.rs::with_cleanup]

## Acceptance

Run the card check, disk-hygiene binary and integration tests, and observe a timer apply on a configured single-UID host after deployment. [deploy/systemd/pg-disk-hygiene.service:11]

## Workstation follow-up at 8dd021459

D-7353 uses the existing own-user setting after site approval. PID inventory
ignores reference-free kernel threads, even if they remain visible and report
UID 0. Live userspace processes still require the evidence defined above.
Exercise both cases with synthetic proc entries.

Hygiene also considers owned, top-level incident scratch families in literal
`/tmp`. It uses a six-hour minimum for `pg-*`, `memgraph-*`,
`native-writer-e2e-*` and `alphafix-*`, and 24 hours for `tmp.*` and
`run-*`. Existing lease-aware rules take precedence. Apply the normal
freshness, ownership, path and process guards. Configure writer and test
`TMPDIR` on the work drive through the proposed site diff.
