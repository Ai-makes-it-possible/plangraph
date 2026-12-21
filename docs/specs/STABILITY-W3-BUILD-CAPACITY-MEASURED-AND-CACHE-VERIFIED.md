# STABILITY-W3-BUILD-CAPACITY-MEASURED-AND-CACHE-VERIFIED

- plan_source. Supplied sb7 order of 2026-12-21, `plangraph:STABILITY-W3-BUILD-CAPACITY-MEASURED-AND-CACHE-VERIFIED`.
- base commit. `6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad`
- card SHA-256. `a7cd357a2b6c569da76864ece89af55d282a80598234496c500f98bf891e80ba`
- tree SHA-256. `ec38f78f51a241b8f6065b94b354c65e384d4579cbdf64da61559d054a4180ce`
- evidence_after_deploy. Capture per-step slot ramp metrics and the retained cap, including queue delay, primary occupancy, duplicate builds, disk/memory headroom, OOMs and native-check sccache hit rate.

## Objective

Size the Rust build pool from measured disk and memory under a host cap, schedule primary-target users, and verify native compiler cache behavior.

## Decision sources

`rust/worker-core/src/cargo_pool.rs::configured_slot_count_for` already considers disk and a resource limit. `::resource_slot_limit` currently clamps a baseline capacity above zero. `rust/worker-core/src/host_profile.rs::parse` owns host configuration. `rust/pg-spawnd/src/native_writer_session.rs` and `rust/pg-spawnd/src/native_writer_review.rs::checks_run` are the writer and check callers. `rust/worker-core/src/compiler_cache.rs::configure` already configures compiler-cache use. Provide explicit zero admission when current resources cannot safely admit another build.

Shared implementation scope. Apply this part after `plangraph:IMPROVE-PROPAGATION-CHECK`, `plangraph:RULES-LOOSENED-PORTED-MEANS-PYTHON-DELETED` within one implementation batch and one owner. These parts edit shared paths (`docs/TESTING.md`, `docs/ci-gate.md`, `docs/host-tools.md`). The coordinator records the declared predecessor edges if the parts are dispatched separately.

## State and ownership

The receiving host samples available disk at the chosen target mount, available memory and current leases. Derive the admissible pool size as the minimum of measured resource room, configured host cap and applicable hard limit. Zero is a deliberate wait, cannot start a compiler or evict a live user, and has a reported reason. Serialize primary-target writers and policy prebuilds through the existing lease mechanism, with recheck under lease immediately before cleanup. Release on failure and expiry per current pool ownership. Reusing a target must respect existing and in-flight owners.

## Call paths

Apply the measured decision at native writer sessions, policy builds, and fast checks. Keep `rust/worker-core/src/cargo_pool.rs::pool_slots` for target inventory path construction, which clamps its count. Pass the explicit measured admission result to consumers before they construct inventory paths. A zero result allows neither a primary build lease nor a new check target. In `rust/plangraph-cli/src/fast_check_queue.rs::resolve_with_cap`, branch on zero before slicing the slot list or acquiring a temporary target. Immediate callers receive the existing typed busy result. Timed callers consume their existing deadline while remeasuring capacity on retry, then acquire after recovery or return busy at deadline. Retain the positive-capacity one-slot fallback only where policy permits. In `rust/plangraph-cli/src/fast_check_target.rs`, handle the empty/one-slot case and replace fixture assumptions such as indexing `own[0]` with explicit configured capacity or safe assertions. In `rust/plangraph-cli/src/ci_select/preflight_cargo.rs`, apply the same admission before target lease and on `PolicyBuild::acquire` retries. `preflight_session.rs` only binds the revision and temporary target name. Record primary lock occupancy and duplicate compilation by target and compatible build shape. Collect cache-stat deltas through `rust/worker-core/src/compiler_cache.rs::stats` and publish hit/miss counts and gaps.

Write each planned docs-map fragment as the single canonical rule shown in its tree row. Update the applicable existing mapped documents in the same implementation change.

## Reuse

Reuse `rust/worker-core/src/cargo_pool_telemetry.rs::record_lock_wait`, `::record_check_queue`, `rust/worker-core/src/cargo_pool_trim.rs::hygiene_slot_leased` and `rust/plangraph-cli/tests/sccache.rs`. Extend existing host configuration rather than another cap store.

## Tests

`cargo_pool_capacity_allows_zero_and_honors_host_cap` exercises capacity and occupied-target fixtures. `cargo_pool_reclaim_cannot_touch_live_lease` exercises a racing acquire and reclaim. `fast_checks_zero_admission_never_launches_or_creates_temp_target` drives the immediate and timed paths, including recovery before deadline, sustained zero, and one-slot capacity. `native_build_primary_users_share_schedule` covers writer, PolicyBuild lease retries and check coordination. `native_checks_publish_cache_stats` uses a controlled wrapper and cache-stat sample.

## Non-goals

Keep the current compiler cache deployment and exclusive reclamation boundary. No workload ramp or host configuration changes are part of the spec handoff.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test cargo_pool && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test fast_checks --test sccache && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test native_build_capacity`. Verify that all named fixtures are selected and compare the recorded live evidence to the pinned inputs where required. Resolve the open questions that affect implementation or live acceptance before enabling the corresponding behavior.

## Open questions

- Will primary users share the existing lease or move compatible workload to separately leased targets? Default proposed is shared scheduling first, with occupancy data deciding whether a move needs a follow-up.
- Which headroom per build and ramp guardrails should be used? Keep existing limits as baseline or pre-register host-specific measured values before the ramp. Default proposed is keep existing limits until baseline and owner-approved thresholds are available.
