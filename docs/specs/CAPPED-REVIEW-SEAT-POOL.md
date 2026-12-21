# CAPPED-REVIEW-SEAT-POOL

- plan_source. Supplied keeper digest for `plangraph:CAPPED-REVIEW-SEAT-POOL` in batch sb19-1102. SHA-256 of the reviewed input 22f5d0af58ccd4112a3dcb5468ccedc0ec9fa3130b3ce6cb41387d9eac42d70d
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 99db5c573d64748407ce7f220683964c2797fe3c7f9266631d5d29020f643115
- tree SHA-256. ce4d3c8386c6cd4b6893810b7b16a24010ae417521a6261fe2471eb4d59bff7c
- evidence_after_deploy. Deploy through the pr2-owned entry and record pool cap, an occupied-slot refusal, concurrent hygiene and a survivor that keeps its slot after cancellation.

## Objective

Bound native fallback review Cargo storage in a fixed home-cache pool with continuous ownership from preparation through teardown.

## Decision sources

D-6826 and D-6887 govern the cutover after MOUNT-SAFE-CARGO-TRIM and DISK-PRESSURE-RECLAIM. Main now allocates a per-run private target in `rust/pg-spawnd/src/review_cargo.rs::prepare` and reclaims it in `rust/pg-spawnd/src/review_cargo.rs::finishing`. Use their ownership and survivor evidence with a fixed pool for the fallback path. This narrows the target allocation rule in LE-REVIEW-SHARED-CARGO-TARGET-IN-TMP-UNBOUNDED for native fallback. Keep the existing worker-provided target and direct seat ownership.

## State and ownership

Configure a fixed count and aggregate budget for dedicated slots at the existing managed home pool. Reuse the configured per-slot cap. The Rust parent acquires and records a lease before starting the fallback adapter. Move a single owned lease with the prepared launch across queueing, split dispatch and retry until the receiving supervisor accepts it. If two attempts overlap they require two leases. Failed serialization, flush, queue abandonment or refused start releases only the matching unused generation. Retain lease protection until owned processes and recorded survivors are proven gone. Hygiene may reclaim idle slots, with mount, ownership and generation rechecks. Enforce the aggregate cap even if individual abandoned slots are below cap. Keep slot directory and lock identity stable while hygiene trims contents under the exclusive mount-safe lease. The old replan's split and retry behaviors apply through the current native launch and finish paths.

## Call paths

Use `rust/pg-spawnd/src/launch.rs::request_for_launch` and `rust/pg-spawnd/src/review_cargo.rs::handoff` for parent preparation. Carry ownership through queued and split paths through `rust/pg-spawnd/src/runs.rs::spawn_using` and `rust/pg-spawnd/src/runs.rs::start_prepared` and retry in `rust/pg-spawnd/src/review_retry.rs:603`. Supply the already-owned target to the adapter through the environment. Keep the lease handle in `PreparedLaunch.cargo_target`, which `rust/pg-spawnd/src/runs.rs:167` destructures. Reject an adapter response whose `CARGO_TARGET_DIR` differs from that target. Keep the direct seat adapter's current lease protocol. Change discovery and startup probe alongside allocation to use the same fixed layout instead of the temporary-path classification.

- E1. Exercise `test_fallback_review_card_resolves_inside_the_capped_home_pool` at its entry point described below.
- E2. Exercise `test_launch_spec_write_or_flush_failure_releases_caller_owned_slot` at its entry point described below.
- E3. Exercise `queued_empty_slot_survives_hygiene` at its entry point described below.
- E4. Exercise `split_and_retry_keep_the_lease_until_supervisor_accepts` at its entry point described below.
- E5. Exercise `survivor_evidence_prevents_slot_reuse` at its entry point described below.
- E6. Exercise `abandoned_subcap_slots_respect_the_fixed_budget` at its entry point described below.

## Reuse

Use the public pool APIs `rust/worker-core/src/cargo_pool.rs::acquire_slot_with` and `rust/worker-core/src/cargo_pool.rs::slot_lease` and the existing cleanup path in `rust/pg-spawnd/src/review_cargo.rs::finishing`. Preserve tests for positive allocation provenance, mount boundaries and surviving processes.

Extend `rust/worker-core/src/cargo_pool.rs::is_review_slot` and `rust/worker-core/src/cargo_pool.rs::pool_slot_sets` for the existing `slot-review-<id>` namespace. Add fixed-slot enumeration and admission in that same owning module. Extend `rust/worker-core/src/cargo_pool_trim.rs::enforce_review_slots` for aggregate bytes and lease-aware cleanup. Replace `rust/worker-core/src/cargo_cache.rs::review_fallback_primary` and update every caller to use the same managed home primary. Remove temporary-path classification from admission and retain legacy paths only as guarded hygiene inputs.

## Tests

- X1. E1, changed. cargo target pg-spawnd::runs::review_cargo_tests::test_fallback_review_card_resolves_inside_the_capped_home_pool. Asserts B1's outcome. `rust/pg-spawnd/src/runs_review_cargo_tests.rs` (changed).
- X2. E2, changed. cargo target pg-spawnd::runs::review_cargo_tests::test_launch_spec_write_or_flush_failure_releases_caller_owned_slot. Asserts B2's outcome. `rust/pg-spawnd/src/runs_review_cargo_tests.rs` (changed).
- X3. E3, changed. cargo target pg-spawnd::runs::review_cargo_tests::queued_empty_slot_survives_hygiene. Asserts B3's outcome. `rust/pg-spawnd/src/runs_review_cargo_tests.rs` (changed).
- X4. E4, changed. cargo target pg-spawnd::review_retry::cargo_tests::split_and_retry_keep_the_lease_until_supervisor_accepts. Asserts B4's outcome. `rust/pg-spawnd/src/review_retry_cargo_tests.rs` (changed).
- X5. E5, changed. cargo target pg-spawnd::review_retry::cargo_tests::survivor_evidence_prevents_slot_reuse. Asserts B5's outcome. `rust/pg-spawnd/src/review_retry_cargo_tests.rs` (changed).
- X6. E6, changed. cargo target pg_worker_core::cargo_pool_trim::tests::abandoned_subcap_slots_respect_the_fixed_budget. Asserts B6's outcome. `rust/worker-core/src/cargo_pool_trim_tests.rs` (changed).

## Non-goals

Keep sandbox permissions and gate paths in the existing deployment profile. This slice covers fallback review targets.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Prepare and launch with fallback and explicit worker targets, asserting effective target and acquisition provenance. | X1 |
| B2 | E2 | Inject serialization, write, flush and start refusal failures and acquire the freed slot with a new generation. | X2 |
| B3 | E3 | Queue before Cargo initializes the directory, run hygiene and verify the live lease survives. | X3 |
| B4 | E4 | Probe allocation at each handoff and assert there is no unlocked interval for the owned target. | X4 |
| B5 | E5 | Cancel with a live group then show the slot becomes reusable only after verified settlement. | X5 |
| B6 | E6 | Use idle subcap slots, symlink and mount fixtures and verify fixed capacity and aggregate trimming. | X6 |

Run the card check from the checkout root.

```sh
# X1 test_fallback_review_card_resolves_inside_the_capped_home_pool
# X2 test_launch_spec_write_or_flush_failure_releases_caller_owned_slot
# X3 queued_empty_slot_survives_hygiene
# X4 split_and_retry_keep_the_lease_until_supervisor_accepts
# X5 survivor_evidence_prevents_slot_reuse
# X6 abandoned_subcap_slots_respect_the_fixed_budget
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd runs::review_cargo_tests:: && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd review_retry::cargo_tests:: && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib cargo_pool_trim::tests::
```
Verify the Cargo test inventory contains all six named cases and retain the three suite summaries.

## Open questions

- Q1. What fixed slot count and aggregate budget does the pr2 deployment support? Options are the existing explicit site values, or operator-provided dedicated review values within measured headroom. Default is require an explicit approved configuration and defer a host cutover until it is present.
- Q2. Does the current target environment and PreparedLaunch ownership carry every direct-seat and native fallback case without changes to the adapter? Options are reuse the existing environment and ownership handoff, or port and rewire the preparation boundary to Rust in a prerequisite. Default is verify the existing handoff and hold the cutover if a prerequisite is needed.
