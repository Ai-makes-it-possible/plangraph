# STABILITY-W3-BUILD-CAPACITY-MEASURED-AND-CACHE-VERIFIED

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:STABILITY-W3-BUILD-CAPACITY-MEASURED-AND-CACHE-VERIFIED`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `284c5e711ef9e82a261b3459c286173335fb5d2313adad55e7fb4a61f44fde59`
- tree SHA-256. `aa84a6bde120fb1cee61f96164b78f5f9f1fb597f082eea48de5e34fdb6dc96f`
- evidence_after_deploy. Capture per-step slot ramp metrics and the retained cap, including queue delay, primary occupancy, duplicate builds, disk/memory headroom, OOMs and native-check sccache hit rate.

## Objective

Size the Rust build pool from measured disk and memory under a host cap, schedule primary-target users, and verify native compiler cache behavior.

## Decision sources

`rust/worker-core/src/cargo_pool.rs::configured_slot_count_for` already considers disk and a resource limit. `::resource_slot_limit` currently clamps a baseline capacity above zero. `rust/worker-core/src/host_profile.rs::parse` owns host configuration. `rust/pg-spawnd/src/native_writer_session.rs` and `rust/pg-spawnd/src/native_writer_review.rs::checks_run` are the writer and check callers. `rust/worker-core/src/compiler_cache.rs::configure` already configures compiler-cache use. Provide explicit zero admission when current resources cannot safely admit another build.

## State and ownership

The receiving host samples available disk at the chosen target mount, available memory and current leases. Derive the admissible pool size as the minimum of measured resource room, configured host cap and applicable hard limit. Zero is a deliberate wait, cannot start a compiler or evict a live user, and has a reported reason. Serialize primary-target writers and policy prebuilds through the existing lease mechanism, with recheck under lease immediately before cleanup. Release on failure and expiry per current pool ownership. Reusing a target must respect existing and in-flight owners.

## Call paths

Apply the same decision at native writer sessions, policy prebuilds, fast checks and timed wait/retry paths. Record lock occupancy and duplicate compilation by stable target and compatible build shape through existing telemetry. Use the configured native cache, capture deltas over each native check workload with comparable options, and report hits/misses/unavailable samples. Establish a baseline first and record each authorized ramp step before adopting the kept slot count.

## Reuse

Reuse `rust/worker-core/src/cargo_pool_telemetry.rs::record_lock_wait`, `::record_check_queue`, `rust/worker-core/src/cargo_pool_trim.rs::hygiene_slot_leased` and `rust/plangraph-cli/tests/sccache.rs`. Extend existing host configuration rather than another cap store.

## Tests

`cargo_pool_capacity_allows_zero_and_honors_host_cap` drives capacity and occupied-target fixtures. `cargo_pool_reclaim_cannot_touch_live_lease` exercises reclaim and racing acquisition. `native_build_primary_users_share_schedule` verifies writer, prebuild and check coordination. `native_checks_publish_cache_stats` drives cached and uncached fixture calls. The base has the pool/cache wiring but lacks this complete availability and measured ramp contract.

## Non-goals

Keep the current compiler cache deployment and exclusive reclamation boundary. No workload ramp or host configuration changes are part of the spec handoff.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test cargo_pool && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test sccache && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test native_build_capacity`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Will primary users share the existing lease or move compatible workload to separately leased targets? Default proposed is shared scheduling first, with occupancy data deciding whether a move needs a follow-up.
- Which headroom per build and ramp guardrails should be used? Keep existing limits as baseline or pre-register host-specific measured values before the ramp. Default proposed is keep existing limits until baseline and owner-approved thresholds are available.
