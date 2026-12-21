# CAPPED-REVIEW-SEAT-POOL

plan_source. Supplied keeper digest for `plangraph:CAPPED-REVIEW-SEAT-POOL` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `54969f034095b3c46978c7f66e7c0f4450a469a3a1f7261440b761ade1ba9c3b`.
tree SHA-256. `a1ae9ef88b9c2c075e5717ba98c57972ad18a5fc6298fb1774ebdbf82afa58c2`.
evidence_after_deploy. Deploy through the pr2-owned entry and record pool cap, an occupied-slot refusal, concurrent hygiene and a survivor that keeps its slot after cancellation.

## Objective

Bound native fallback review Cargo storage in a fixed home-cache pool with continuous ownership from preparation through teardown.

## Decision sources

D-6826 and D-6887 govern the cutover after MOUNT-SAFE-CARGO-TRIM and DISK-PRESSURE-RECLAIM. Main now allocates a per-run private target in `rust/pg-spawnd/src/review_cargo.rs::prepare` and reclaims it in `rust/pg-spawnd/src/review_cargo.rs::finishing`. Use their ownership and survivor evidence with a fixed pool for the fallback path. This narrows the target allocation rule in LE-REVIEW-SHARED-CARGO-TARGET-IN-TMP-UNBOUNDED for native fallback. Keep the existing worker-provided target and direct seat ownership.

## State and ownership

Configure a fixed count and aggregate budget for dedicated slots at the existing managed home pool. Reuse the configured per-slot cap. The Rust parent acquires and records a lease before starting the fallback adapter. Move a single owned lease with the prepared launch across queueing, split dispatch and retry until the receiving supervisor accepts it. If two attempts overlap they require two leases. Failed serialization, flush, queue abandonment or refused start releases only the matching unused generation. Retain lease protection until owned processes and recorded survivors are proven gone. Hygiene may reclaim idle slots, with mount, ownership and generation rechecks. Enforce the aggregate cap even if individual abandoned slots are below cap. Keep slot directory and lock identity stable while hygiene trims contents under the exclusive mount-safe lease. The old replan's split and retry behaviors apply through the current native launch and finish paths.

## Call paths

Use `rust/pg-spawnd/src/launch.rs::request_for_launch` and `rust/pg-spawnd/src/review_cargo.rs::handoff` for parent preparation. Carry ownership through queued and split paths through `rust/pg-spawnd/src/runs.rs::spawn_using` and `rust/pg-spawnd/src/runs.rs::start_prepared` and retry in `rust/pg-spawnd/src/review_retry.rs:603`. Supply the already-owned target through the existing worker-target launch field. Keep the direct seat adapter's current lease protocol. Change discovery and startup probe alongside allocation to use the same fixed layout instead of the temporary-path classification.

## Reuse

Use the public pool APIs `rust/worker-core/src/cargo_pool.rs::acquire_slot_with` and `rust/worker-core/src/cargo_pool.rs::slot_lease` and the existing cleanup path in `rust/pg-spawnd/src/review_cargo.rs::finishing`. Preserve tests for positive allocation provenance, mount boundaries and surviving processes.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `test_fallback_review_card_resolves_inside_the_capped_home_pool` | `rust/pg-spawnd/src/runs_review_cargo_tests.rs` | changed | Prepare and launch with fallback and explicit worker targets, asserting effective target and acquisition provenance. |
| B1 | `test_launch_spec_write_or_flush_failure_releases_caller_owned_slot` | `rust/pg-spawnd/src/runs_review_cargo_tests.rs` | changed | Inject serialization, write, flush and start refusal failures and acquire the freed slot with a new generation. |
| B2 | `queued_empty_slot_survives_hygiene` | `rust/pg-spawnd/src/runs_review_cargo_tests.rs` | changed | Queue before Cargo initializes the directory, run hygiene and verify the live lease survives. |
| X1 | `split_and_retry_keep_the_lease_until_supervisor_accepts` | `rust/pg-spawnd/src/review_retry_cargo_tests.rs` | changed | Probe allocation at each handoff and assert there is no unlocked interval for the owned target. |
| X2 | `survivor_evidence_prevents_slot_reuse` | `rust/pg-spawnd/src/review_retry_cargo_tests.rs` | changed | Cancel with a live group then show the slot becomes reusable only after verified settlement. |
| X3 | `abandoned_subcap_slots_respect_the_fixed_budget` | `rust/worker-core/src/cargo_pool_trim_tests.rs` | changed | Use idle subcap slots, symlink and mount fixtures and verify fixed capacity and aggregate trimming. |

## Non-goals

Keep sandbox permissions and gate paths in the existing deployment profile. This slice covers fallback review targets.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd review_cargo && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --lib cargo_pool_trim
```



## Open questions

- Q1. What fixed slot count and aggregate budget does the pr2 deployment support? Options are the existing explicit site values, or operator-provided dedicated review values within measured headroom. Default is require an explicit approved configuration and defer a host cutover until it is present.
- Q2. Does the current worker-target field carry every direct-seat and native fallback case without changes to the adapter? Options are reuse the existing handoff, or port and rewire the preparation boundary to Rust in a prerequisite. Default is verify the existing handoff and hold the cutover if a prerequisite is needed.
