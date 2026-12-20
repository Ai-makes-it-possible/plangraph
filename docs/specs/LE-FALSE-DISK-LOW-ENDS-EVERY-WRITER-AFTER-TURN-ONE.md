# LE-FALSE-DISK-LOW-ENDS-EVERY-WRITER-AFTER-TURN-ONE

plan_source: Keeper digest, D-5946 / router rule 7.1 and landed 4654cf5c8. The baseline is native writer host-side disk sampling.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 348e0a7411c6b1ef31082296192b40f884546501662f9a3cc979efeeb0e4e4ce

tree SHA-256: d44fc834732d27bd20f3eee17960151a67fb176c79213fdb1c43494b318d5ed5

evidence_after_deploy: Read back a native canary using the actual host counters, and exercise the oversight alert with injected refusal events and an independently measured ample filesystem.

## Objective

Detect repeated native writer disk-floor refusals that disagree with a fresh reading on the same filesystem.

## Decision sources

The base already samples host paths (`rust/pg-spawnd/src/native_writer_host.rs::worktree_free` and `::free`) and records limiting path and bytes (`native_writer.rs::DiskSample::require`). The active turn guard lives at `native_writer_session.rs::execute_with_disk_guard`. D-5946 sets the start and running floors. The new threshold is three or more distinct native refusals in a rolling hour when the refusal path independently shows more than 20 GB free, measured as 20,000,000,000 bytes.

## State and ownership

Each owner-host oversight pass counts unique run ID and terminal attempt, for the last 3600 seconds, grouped by recorded filesystem identity and path. Read only local authoritative records; mirrored rows supply no sample. Decode the existing reason fields using the exact native diagnostic shape and retain support for paths containing spaces. Reject unidentifiable paths and record partial coverage. Independently stat the named path on the owner host in the same pass and require fresh data from that filesystem. A disappeared worktree, unknown mount or unreadable probe is unknown. The oversight inbox deduplicates by host and filesystem and resolves after a complete pass no longer sees the condition.

## Call paths

Register the check alongside `disk.free` and reuse the existing disk probe and operational inbox.

## Reuse

Retain `native_writer_base_tests.rs::native_disk_admission_uses_the_host_filesystem_counters` and `::host_reaps_a_writer_when_disk_crosses_the_stop_floor`. The alert never changes admission or terminates a process.

## Tests

- `disk_refusal_alert_requires_three_distinct_events_and_live_free_bytes` drives the oversight check with two and three refusals, a duplicate mirror, wrong host, expired event, an exact 20 GB boundary and a low/unreadable filesystem.
- The existing native writer host-counter and in-turn stop regressions remain in the card check. Observe a long enough live canary to reach the second turn and compare the native sample with the owner host’s actual filesystem.

## Non-goals

No floor, cleanup or target-placement changes. All new code and tests are Rust.

## Acceptance

Pass the card checks. Attach the live counter readback and the deduplicated injected alert receipt.
