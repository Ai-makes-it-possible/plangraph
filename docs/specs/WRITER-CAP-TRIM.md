# Trim independently idle writer caches before a busy-cap refusal

plan_source: Supplied item `plangraph:WRITER-CAP-TRIM`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: e1fbde68fcbd01f6a2a91a0893b6678026a80b48d72ce5ca7d9ed648bcd31690
tree SHA-256: 5b87afe94f18896fdd2d38027e6815635acb534b80dfae453c885e9bc1622e72
evidence_after_deploy: Record the deploy disposition and a before/after busy-cap report if the installed admission path is rolled out.

## Objective

Give a busy writer-cap admission one mount-safe trim and fresh measurement while preserving caches an active or review build can use.

## Decision sources

The item depends on `MOUNT-SAFE-CARGO-TRIM`, `CAPPED-REVIEW-SEAT-POOL` and `NATIVE-REFUSAL-STATUS`. `src/plangraph/spawner/host_ready.py::local_disk_admission` measures cap and immediately refuses its active busy branch. Determine trim eligibility from mount and inode identity, complete process reference inventory, writer-slot ownership and the same independent lease used by builds. Modification time cannot prove idleness.

## State and ownership

Under the existing admission window, one Rust attempt leases each eligible whole writer slot exclusively and revalidates identity and ownership immediately before deletion. Skip active primary build units, review slots, unknown or leased output, nested mounts and symlinks. Record skipped evidence and measure again before granting admission. Preserve the busy refusal when safe cleanup cannot make room. Dry runs do not trim. A crash releases process-owned leases and a retry remeasures.

## Call paths

The existing native target admission triggers this mode, including forwarded launches. Scope trim to the measured device and remaining deadline. Dispatch through `rust/worker-core/src/bin/pg-disk-hygiene.rs::execute_with` and use `rust/worker-core/src/disk_hygiene_plan.rs::reclaim_with_final_protection`. Keep before/after bytes, actual reason and refusal class.

## Reuse

Use existing inventory, final protection, run/PID evidence and cargo-pool leases. The frozen `tests/test_cargo_cap_dead_runs.py` captures compatibility. Implement the new tests in Rust.

## Tests

- `test_busy_cap_trims_idle_slot_and_remeasures_before_deciding` drives admission with one idle slot and one active writer.
- `test_busy_primary_build_units_survive_admission_trim` protects a live primary build and checks continued refusal.
- `writer_trim_mode_preserves_leased_and_review_slots` covers nested mounts, stale inventories, incomplete process evidence and reacquired leases.

## Non-goals

No age-based trim, review pool cleanup or new Python policy. Review deletion safety before enabling live use.

## Acceptance

Run the card checks in order and verify an admission succeeds only after remeasurement. Keep the legacy tests frozen.

## Open questions

- How does the native admission caller switch? The options are land the Rust caller prerequisite, or a one-line invocation using a specifically authorized D-7358 merge-unblock valve. The proposed default is the Rust caller prerequisite. For the second option, stay within ten changed Python lines across the PR and limit edits to deletions and the one invocation.
