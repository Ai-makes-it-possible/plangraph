# Trim independently idle writer caches before a busy-cap refusal

plan_source: Supplied item `plangraph:WRITER-CAP-TRIM`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: a6895b4271f1245fe1d184be2dff2e3d36549a7006b9fc70e95d63332dc3c6ef
tree SHA-256: 619beb78d4c4c60a6790ea77dfefd22c70b7e4f783fda33c07d802687d6f254c
evidence_after_deploy: Record the deploy disposition and a before/after busy-cap report if the installed admission path is rolled out.

## Objective

Give a busy writer-cap admission one mount-safe trim and fresh measurement while preserving caches an active or review build can use.

## Decision sources

The item depends on `MOUNT-SAFE-CARGO-TRIM`, `CAPPED-REVIEW-SEAT-POOL` and `NATIVE-REFUSAL-STATUS`. `src/plangraph/spawner/host_ready.py::local_disk_admission` measures cap and immediately refuses its active busy branch. Determine trim eligibility from mount and inode identity, complete process reference inventory, writer-slot ownership and the same independent lease used by builds. Modification time cannot prove idleness.

## State and ownership

Under the existing admission window, one Rust attempt leases each eligible whole writer slot exclusively and revalidates identity and ownership immediately before deletion. Skip active primary build units, review slots, unknown or leased output, nested mounts and symlinks. Record skipped evidence and measure again before granting admission. Preserve the busy refusal when safe cleanup cannot make room. Dry runs do not trim. A crash releases process-owned leases and a retry remeasures.

## Call paths

After the native Rust caller prerequisite lands, wire the trim into that admission door, including forwarded launches. Extend `rust/pg-spawnd/src/native_writer_commands.rs::cargo_admission` and exercise it through the `pg-spawnd native-writer` entry used by `rust/pg-spawnd/tests/host_tools.rs:243`. The frozen `host_ready.py` path is a read-only reference. Scope trim to the measured device and remaining deadline. Dispatch through `rust/worker-core/src/bin/pg-disk-hygiene.rs::execute_with` and use `rust/worker-core/src/disk_hygiene_plan.rs::reclaim_with_final_protection`. Keep before/after bytes, actual reason and refusal class.

## Reuse

Use existing inventory, final protection, run/PID evidence and cargo-pool leases. The frozen `tests/test_cargo_cap_dead_runs.py` captures compatibility. Implement the new tests in Rust.

## Tests

- `test_busy_cap_trims_idle_slot_and_remeasures_before_deciding` drives admission with one idle slot and one active writer.
- `test_busy_primary_build_units_survive_admission_trim` protects a live primary build and checks continued refusal.
- `writer_trim_mode_preserves_leased_and_review_slots` covers nested mounts, stale inventories, incomplete process evidence and reacquired leases.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/pg-spawnd/tests/host_tools.rs` | changed | new `test_busy_cap_trims_idle_slot_and_remeasures_before_deciding`, `test_busy_primary_build_units_survive_admission_trim` |
| `rust/worker-core/src/bin/pg_disk_hygiene/writer_trim_tests.rs` | new | new `writer_trim_mode_preserves_leased_and_review_slots` |

## Non-goals

No age-based trim, review pool cleanup or new Python policy. Review deletion safety before enabling live use.

## Acceptance

Run the card checks in order and verify an admission succeeds only after remeasurement. Keep the legacy tests frozen.

Before dispatch, derive each docs-map filename from the exact source path in its tree row and resolve the placeholder in the executable card and matching tree (`CONTRIBUTING.md:517`). The public specs retain the descriptive placeholders. A placeholder is a planning reference and grants no write access.

## Open questions

- How does the native admission caller switch? The options are land the Rust caller prerequisite, or a one-line invocation using a specifically authorized D-7358 merge-unblock valve. The card scopes the Rust caller prerequisite and subsequent Rust-only change. The second option would require fresh owner authorization and a revised card. It is outside the approved scope.
