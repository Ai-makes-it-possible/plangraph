# LE-WRITER-SPILLOVER-IDLES-A-HOST-WHILE-ANOTHER-HAS-FREE-PLACES

- plan_source. Keeper item `plangraph:LE-WRITER-SPILLOVER-IDLES-A-HOST-WHILE-ANOTHER-HAS-FREE-PLACES`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `db4d68de2cc42d7547592c0a79fd9f4df4fc2b9c225589dd40fc26b2305b594a`.
- tree SHA-256. `cb15bb1a5e5a6d04c5cfc0c0426ba817aa528ed71447db0571cd9b3325a96ab5`.
- evidence_after_deploy. Record the host samples and selected host for ready jobs on more than one work host, plus a disk-wait recovery and an idle-host alarm fixture.

## Objective

Use free writer places on eligible work hosts, queue writers while healthy cleanup frees disk and alarm on sustained unused capacity during a ready backlog.

## Decision sources

- The incident names the Python memory-only branch src/plangraph/spawner/overflow.py::decide. It is reached via seat_spawn.py:452 and overflow.py:1100 and :1119. Preserve the public call shape with one native bridge in the existing function and delete its Python ranking body. Native launch already exists in rust/pg-spawnd/src/placement.rs::native_spawn and writer place policy in native_writer_policy.rs. Route both through one Rust policy.
- Rule 3.115 (D-7070, router/DECISIONS.md:178) restricts default placement to admitted work hosts. The keeper's 15 December order adds explicit free places and CPU fitness. Use a fresh, matching registry and host-ready sample with enough post-reservation RAM and the existing disk floor on the selected target device. Compute available places under existing host/project limits, or existing derived limit when no override applies. Never qualify an orchestration-only host.
- Rank qualifying hosts by free RAM, descending, with host ID as deterministic tie break. Use a valid host-profile CPU threshold and the readiness sample's matching CPU measure. A known below-threshold host outranks a known high-CPU host. When every qualifying host is high, use the RAM order. Treat unavailable CPU as unknown and use it only when no known below-threshold host qualifies, reporting the missing measurement. Preserve existing review-role routing and explicit placement restrictions.

## State and ownership

The dispatch worker owns one queued request and existing per-host admission owns its writer place and target reservation. A losing admission rechecks remaining hosts with fresh facts. Release partial reservations on definite refusal and reconcile ambiguous transport results by run identity before trying elsewhere. If disk alone excludes all eligible hosts, use the most recent healthy disk-hygiene and ended-run Cargo-pool reap reports for the affected devices. Healthy cleanup leaves the request queued with a reason and bounded retry cadence. A missing, stale or failed cleanup receipt raises a named alarm while the request stays recoverable. Disk pressure cannot admit a writer or become a terminal failed launch. Explicit deployment errors retain their typed cause.

## Call paths

Use the same ranker on native automatic placement, forward/retry and the Python compatibility entry. Keep preview pure, with no claim or cleanup. The feeder consumes queued status and retains the logical request without consuming a writer slot. Extend rust/plangraph-cli/src/oversight/checks/writer_balance.rs::observe to track continuous eligibility with zero writers and authoritative ready backlog for 15 minutes. Reset the span on stale data, no ready work or loss of eligibility. This replaces the current dependence on another host being at its writer limit.

## Reuse

Extend rust/worker-core/src/package_placement.rs::ranked and package_placement_resources.rs::choose_with_pressure. Reuse existing forwarding, place counting, disk floor and admission locks. Keep Python configuration/compatibility functions still used by unrelated callers. Before deleting a ranking test, reproduce its assertions in Rust. Keep existing unaffected Python consumers and tests runnable.

## Tests

- `writer_spillover_uses_free_places_and_cpu_threshold` drives native automatic dispatch and the compatibility projection with full, slow, ready and stale hosts. Test all-high fallback, invalid or missing samples, deterministic ties and preservation of explicit-host constraints.
- `writer_spillover_queues_for_disk_and_retries_one_request` drives all-disk-low, healthy cleanup followed by recovery, failed cleanup alarm and concurrent admission. Assert no duplicate run or leaked reservation. Verify a remote prelaunch failure is visible with its typed cause.
- `writer_balance_alarms_after_15_minutes_of_unused_ready_capacity` drives the oversight state with a sampled backlog and an eligible zero-writer host. Test reset and a stale poll.

## Non-goals

Changing review placement, increasing fixed fleet limits or deleting active worker state are outside scope.

## Acceptance

Run both Rust targets and a bounded live canary on multiple eligible work hosts. Record end-to-end place, disk and RAM inputs, the selected host and the queued recovery.
