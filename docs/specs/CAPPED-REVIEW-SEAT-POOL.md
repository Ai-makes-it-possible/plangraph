# CAPPED-REVIEW-SEAT-POOL

- plan_source. Supplied keeper digest for `plangraph:CAPPED-REVIEW-SEAT-POOL` in batch sb19-1102. SHA-256 of the reviewed input 22f5d0af58ccd4112a3dcb5468ccedc0ec9fa3130b3ce6cb41387d9eac42d70d
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 5f50a35b5ff988849139f620a40baf36480205b06efa33dac1888cec9064abd6
- tree SHA-256. 90e46e52fbe1e1eeb1aeee71f7b0c946dcadd5ec264d0ce55cdf1aabcb6966c1
- evidence_after_deploy. Deploy through the pr2-owned entry and record pool cap, an occupied-slot refusal, concurrent hygiene and a survivor that keeps its slot after cancellation.

## Objective

Bound native fallback review Cargo storage in a fixed home-cache pool with continuous ownership from preparation through teardown.

## Decision sources

D-6826 and D-6887 govern the cutover after MOUNT-SAFE-CARGO-TRIM and DISK-PRESSURE-RECLAIM. Main now allocates a per-run private target in `rust/pg-spawnd/src/review_cargo.rs::prepare` and reclaims it in `rust/pg-spawnd/src/review_cargo.rs::finishing`. Use their ownership and survivor evidence with a fixed pool for the fallback path. This narrows the target allocation rule in LE-REVIEW-SHARED-CARGO-TARGET-IN-TMP-UNBOUNDED for native fallback. Keep the existing worker-provided target and direct seat ownership.

## State and ownership

Configure a fixed count and aggregate budget for dedicated slots at the existing managed home pool. Reuse the configured per-slot cap. The Rust parent acquires and records a lease before starting the fallback adapter. Move a single owned lease with the prepared launch across queueing, split dispatch and retry until the receiving supervisor accepts it. If two attempts overlap they require two leases. Failed serialization, flush, queue abandonment or refused start releases only the matching unused generation. Retain lease protection until owned processes and recorded survivors are proven gone. Hygiene may reclaim idle slots, with mount, ownership and generation rechecks. Enforce the aggregate cap even if individual abandoned slots are below cap. Keep slot directory and lock identity stable while hygiene trims contents under the exclusive mount-safe lease. The old replan's split and retry behaviors apply through the current native launch and finish paths.

## Call paths

Use `rust/pg-spawnd/src/launch.rs::request_for_launch` and `rust/pg-spawnd/src/review_cargo.rs::handoff` for parent preparation. Carry ownership through queued and split paths through `rust/pg-spawnd/src/runs.rs::spawn_using` and `rust/pg-spawnd/src/runs.rs::start_prepared` and retry in `rust/pg-spawnd/src/review_retry.rs:603`. Supply the already-owned target to the adapter through the environment. Keep the lease handle in `PreparedLaunch.cargo_target`, which `rust/pg-spawnd/src/runs.rs:167` destructures. Reject an adapter response whose `CARGO_TARGET_DIR` differs from that target. Keep the direct seat adapter's current lease protocol. Change discovery and startup probe alongside allocation to use the same fixed layout. Extract the retry-to-supervisor run-spec and finish-hook construction around `rust/pg-spawnd/src/review_retry.rs:603` into the private `review_retry/cargo_handoff.rs` module. Move the existing block before extending it, preserve its retry ownership and error ordering, and keep `review_retry.rs` at or below the pinned 983 lines. Keep the new module within 160 lines.

- E1. Exercise `test_fallback_review_card_resolves_inside_the_capped_home_pool` at its entry point described below.
- E2. Exercise `test_launch_spec_write_or_flush_failure_releases_caller_owned_slot` at its entry point described below.
- E3. Exercise `queued_empty_slot_survives_hygiene` at its entry point described below.
- E4. Exercise `split_and_retry_keep_the_lease_until_supervisor_accepts` at its entry point described below.
- E5. Exercise `survivor_evidence_prevents_slot_reuse` at its entry point described below.
- E6. Exercise `abandoned_subcap_slots_respect_the_fixed_budget` at its entry point described below.

## Reuse

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Use the public pool APIs `rust/worker-core/src/cargo_pool.rs::acquire_slot_with` and `rust/worker-core/src/cargo_pool.rs::slot_lease` and the existing cleanup path in `rust/pg-spawnd/src/review_cargo.rs::finishing`. Preserve tests for positive allocation provenance, mount boundaries and surviving processes.

Move review classification and enumeration out of `rust/worker-core/src/cargo_pool.rs::is_review_slot` and `rust/worker-core/src/cargo_pool.rs::pool_slot_sets` into the owning `cargo_pool/review_fixed.rs` child. Keep the public pool entry points as forwarding dispatch and add fixed-slot admission and canonical home-primary resolution in that child. Retire `rust/worker-core/src/cargo_cache.rs::review_fallback_primary` and its temporary-path classifier after switching all admission and hygiene callers. The discovery parent replaces its existing fallback and candidate selection with the shared layout without growing. Move `rust/worker-core/src/cargo_pool_trim.rs::enforce_review_slots` into `cargo_pool_trim/review_budget.rs`, preserving its boundary, locks and callers before adding aggregate accounting and lease-aware cleanup. Keep legacy targets only as guarded hygiene inputs.

The ceilings in this packet govern this slice. LE-DISK-HYGIENE-DEFERS-ALL-CLEANUP-WHILE-ANY-BUILD-RUNS owns a separate cleanup change and its budgets apply to that change. Schedule the overlapping writes sequentially and re-pin the later packet against the first landed change. Keep any earlier stricter ceiling that already applies on that base. This slice adds no growth allowance to a shared parent.

## Tests

Register the retry cases as `cargo_tests::pool_tests` and the aggregate-cap cases as `cargo_pool_trim::tests::review_budget_tests`. Move related trim fixtures to that child before adding its registration so the legacy parent does not grow. Retain the existing retry survivor fixture used by the heldout check.

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target pg-spawnd::runs::review_cargo_tests::test_fallback_review_card_resolves_inside_the_capped_home_pool. Asserts B1's outcome. `rust/pg-spawnd/src/runs_review_cargo_tests.rs` (new test, changed file).
- X2. E2, changed. cargo target pg-spawnd::runs::review_cargo_tests::test_launch_spec_write_or_flush_failure_releases_caller_owned_slot. Asserts B2's outcome. `rust/pg-spawnd/src/runs_review_cargo_tests.rs` (new test, changed file).
- X3. E3, changed. cargo target pg-spawnd::runs::review_cargo_tests::queued_empty_slot_survives_hygiene. Asserts B3's outcome. `rust/pg-spawnd/src/runs_review_cargo_tests.rs` (new test, changed file).
- X4. E4, changed. cargo target pg-spawnd::review_retry::cargo_tests::pool_tests::split_and_retry_keep_the_lease_until_supervisor_accepts. Asserts B4's outcome. `rust/pg-spawnd/src/review_retry/cargo_pool_tests.rs` (new test, new file).
- X5. E5, changed. cargo target pg-spawnd::review_retry::cargo_tests::pool_tests::survivor_evidence_prevents_slot_reuse. Asserts B5's outcome. `rust/pg-spawnd/src/review_retry/cargo_pool_tests.rs` (new test, new file).
- X6. E6, changed. cargo target pg_worker_core::cargo_pool_trim::tests::review_budget_tests::abandoned_subcap_slots_respect_the_fixed_budget. Asserts B6's outcome. `rust/worker-core/src/cargo_pool_trim/review_budget_tests.rs` (new test, new file).

## Non-goals

Keep `docs/SPAWNER.md` at or below its pinned 667 lines through an in-place pointer. Put the details in the other scoped guides. The lane size gate reserves 60 lines from the 728-line cap (`tools/check_file_size.py:55` and `tools/check_file_size.py:56`).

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
sh -ec '
run() {
  row=$1; test_name=$2; shift 2
  output=$(cargo test --locked --manifest-path rust/Cargo.toml "$@" "$test_name" -- --exact --format pretty --color never) || { printf "%s\n" "$output"; return 1; }
  printf "%s\n" "$output"
  printf "%s\n" "$output" | grep -Fxq "test $test_name ... ok" || { printf "%s missing passing result: %s\n" "$row" "$test_name" >&2; return 1; }
}
run X1 runs::review_cargo_tests::test_fallback_review_card_resolves_inside_the_capped_home_pool -p pg-spawnd --bin pg-spawnd
run X2 runs::review_cargo_tests::test_launch_spec_write_or_flush_failure_releases_caller_owned_slot -p pg-spawnd --bin pg-spawnd
run X3 runs::review_cargo_tests::queued_empty_slot_survives_hygiene -p pg-spawnd --bin pg-spawnd
run X4 review_retry::cargo_tests::pool_tests::split_and_retry_keep_the_lease_until_supervisor_accepts -p pg-spawnd --bin pg-spawnd
run X5 review_retry::cargo_tests::pool_tests::survivor_evidence_prevents_slot_reuse -p pg-spawnd --bin pg-spawnd
run X6 cargo_pool_trim::tests::review_budget_tests::abandoned_subcap_slots_respect_the_fixed_budget -p pg-worker-core --lib
'
```
The command runs each fully qualified test with `--exact` and requires its exact passing result line. Missing, ignored or failed tests fail acceptance. Retain the six named results.

Run the card’s separate heldout check as well as the main check.

## Open questions

- Q1. What fixed slot count and aggregate budget does the pr2 deployment support? Options are the existing explicit site values, or operator-provided dedicated review values within measured headroom. Default is require an explicit approved configuration and defer a host cutover until it is present.
- Q2. Does the current target environment and PreparedLaunch ownership carry every direct-seat and native fallback case without changes to the adapter? Options are reuse the existing environment and ownership handoff, or port and rewire the preparation boundary to Rust in a prerequisite. Default is verify the existing handoff and hold the cutover if a prerequisite is needed.
