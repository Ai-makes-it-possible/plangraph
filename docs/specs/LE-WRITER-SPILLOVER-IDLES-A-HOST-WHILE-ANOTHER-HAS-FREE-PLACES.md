# LE-WRITER-SPILLOVER-IDLES-A-HOST-WHILE-ANOTHER-HAS-FREE-PLACES

- plan_source. Keeper item `plangraph:LE-WRITER-SPILLOVER-IDLES-A-HOST-WHILE-ANOTHER-HAS-FREE-PLACES`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `9b6b98232e5d8aa0064d607447af2b8458623530d587491191d326dd227fd345`.
- tree SHA-256. `04f238d44928f8f73b01413c900959820c6a021ff72806f9cf4e76ccfc96cac3`.
- evidence_after_deploy. Record the host samples and selected host for ready jobs on more than one work host, plus a disk-wait recovery and an idle-host alarm fixture.

## Objective

Use free writer places on eligible work hosts, queue writers while healthy cleanup frees disk and alarm on sustained unused capacity during a ready backlog.

## Decision sources

- The incident names the Python memory-only branch src/plangraph/spawner/overflow.py::decide, reached at seat_spawn.py:452 and overflow.py:1100,1119. Port its policy and preserve its normal entry point with one Python call line. Route native automatic writer placement at rust/pg-spawnd/src/placement.rs::native_spawn through the same Rust policy. Keep non-writer selection behavior.
- Rule 3.115 (D-7070) restricts default placement to admitted work hosts. Use fresh matching host samples, the existing writer occupancy and host/project place limits, post-reservation RAM and measured free disk on the selected device. Missing CPU capacity (zero cores, absent, negative or non-finite load) is still a refusal. Use existing rust/worker-core/src/host_profile.rs::placement_cpu_threshold for the per-host CPU cutoff, with Policy.max_load_per_core as its legacy fallback and the existing resolver's default. No new profile field.
- For automatic writers only, move the `load gate` comparison out of package_placement.rs::refusal and into the rank key. A qualifying host at or above its valid load-per-core threshold is high. Sort by (nonfallback before fallback, below-threshold before high, descending available RAM, preferred before nonpreferred for equal RAM, lexicographic host ID). Explicit host restrictions and disallowed fallback remain hard admission rules. If every qualifying host in the permitted tier is high, pick its highest-RAM host. The existing hard load refusal continues for non-writer paths. Log CPU tier, available RAM and place inputs.

## State and ownership

The dispatch worker owns one queued request and existing per-host admission owns its writer place and target reservation. A losing admission rechecks remaining hosts with fresh facts. Release partial reservations on definite refusal and reconcile ambiguous transport results by run identity before trying elsewhere. If disk alone excludes all eligible hosts, use the most recent healthy disk-hygiene and ended-run Cargo-pool reap reports for the affected devices. Healthy cleanup leaves the request queued with a reason and bounded retry cadence. A missing, stale or failed cleanup receipt raises a named alarm while the request stays recoverable. Disk pressure cannot admit a writer or become a terminal failed launch. Explicit deployment errors retain their typed cause.

## Call paths

Extend the existing `pg-spawnd native-writer-policy placement-decide` JSON bridge in native_writer_policy.rs::execute. Request is one JSON object containing the existing signature's `local_mem_mb`, `role_mb`, `floor_mb`, `ready_records`, `public`, `remote_first`, `local_refusal`, `host_order`, `compare_local`, `local_fallback`, `last_resort`, `remote_required`, and `leg`. Keep nested readiness rows as produced by ready_records and reject wrong types and unknown fields. Output on success is exactly `{"host": <string-or-null>, "reason": <string>}` for compatibility with Decision. An admitted local host still has null host and its established local reason. A queued state carries null host and its existing queued reason. Native dispatch consumes the typed decision before projection. Nonzero denotes invalid input or infrastructure failure; the caller cannot fall back to old ranking.

Replace the body of overflow.py::decide from `local_reason = ...` through its final return with the single call line `return Decision(**live_native_writers(locals(), action='placement-decide'))`. Keep its signature and existing import of live_native_writers (host_ready_source.py:874). Preserve compatibility helpers still referenced independently. Reuse native forwarding and recheck target reservations on retries. Preview remains pure.

Have rust/plangraph-cli/src/feeder/runtime.rs publish `ready_writer_items` for live, authoritative, pre-launch `selection::eligible` rows excluding held or parked items through its normal feeder event stream. Zero is valid; no complete ready/running input yields null. Use alpha.rs::evaluate to read the latest complete live feeder event through the existing bounded feeder event reader and pass the count and event time to writer_balance.rs::observe. Authoritative backlog needs a record younger than or equal to five minutes; a missing, stale or future sample resets elapsed idle time. Only a currently eligible host with zero writers and a positive ready count starts or continues the 15-minute span. Feed that row through alpha.rs::idle_alarm without depending on a loaded peer.

## Reuse

Use rust/worker-core/src/package_placement.rs::ranked and package_placement_resources.rs::choose_with_pressure with typed native and compatibility adapters, HostProfile::placement_cpu_threshold, existing forwarding, disk floors and place reservations. Keep one ranking policy. Reuse the guarded feeder event reader in oversight/checks/feeder.rs rather than create a second unbounded tail reader.

## Tests

- `writer_spillover_uses_free_places_and_cpu_threshold` drives native dispatch and the JSON projection with fresh/stale hosts, all-high fallback, fallback and preferred precedence, invalid CPU and explicit-host restrictions.
- `writer_spillover_queues_for_disk_and_retries_one_request` tests healthy cleanup recovery, a named failed-cleanup alarm, concurrent admission and a typed remote prelaunch failure.
- `writer_spillover_bridge_preserves_decide_contract` starts the installed Rust subcommand and exercises the Python decide caller from the existing fixture interpreter with unchanged source. Port and then delete these pure Python checks and their decorators: test_spawner_overflow.py's test_best_host, test_local_room, test_refused and test_negative_readiness_is_malformed, and test_spawner_overflow_caps.py's test_headroom_ranking, test_remote_low_disk_uses_next_host, test_bad_disk_readiness_skips_host and test_remote_work_drives_selects_eligible_drive_or_overflows. Keep the mixed registry/ready-record tests and cover the changed axis in Rust. Fixture acceptance must use the actual binary, not a fake ranker.
- `writer_balance_alarms_after_15_minutes_of_unused_ready_capacity` drives alpha.rs with authoritative ready counts, zero writers and eligible place/disk/RAM. Exercise stale, empty, malformed and missing feeder rows and a lost disk floor.

## Non-goals

Changing review placement, increasing fixed fleet limits or deleting active worker state are outside scope.

## Acceptance

Run both Rust targets and a bounded live canary on multiple eligible work hosts. Record end-to-end place, disk and RAM inputs, the selected host and the queued recovery.
