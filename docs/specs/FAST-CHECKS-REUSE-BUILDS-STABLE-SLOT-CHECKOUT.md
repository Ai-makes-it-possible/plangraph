# FAST-CHECKS-REUSE-BUILDS-STABLE-SLOT-CHECKOUT

- plan_source. Keeper item `plangraph:FAST-CHECKS-REUSE-BUILDS-STABLE-SLOT-CHECKOUT`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `fa891718e4a187bcef250853f6ebc566841784819fdc7ac8bfd5a230699f7765`.
- tree SHA-256. `2f731d6ce87b1937a7ddce8a6a790b3b71c1aa5ecf802941f9c5240712e7d4fa`.
- evidence_after_deploy. After authorized rollout to one eligible work host, attach the fixed-head comparison, slot and checkout identity, dirty crate sets, cache outcomes, bytes written and wall times to the item. Record further hosts only after their own readbacks (router rules 3.112 and 3.115, D-7070).

## Objective

Demonstrate that consecutive Rust checks reuse one admitted slot and preserve its warm build outputs under routine cleanup.

## Decision sources

- D-7070, router rule 3.115(2), makes build reuse an experiment measured with written bytes and slot creations. D-7059 was an incident capacity grant. Its trim outcome is baseline history. D-7158 and the digest's landed revisions describe implementation already present at this base. D-7205 reinforces warm builds and D-7290 places compiler-cache correctness and rollout with SCCACHE-INSTALLED-AND-USED-ON-EVERY-HOST.
- The digest's disposable-worktree premise is obsolete for owned numbered checks. `fast_check_worktree.rs::lease_slot` leases before `::slot_checkout` and `worktree/detached.rs::refresh_persistent` updates the paired source directory. `cargo_pool.rs::configured_slot_count` already applies disk and core/RAM limits with the configured override and reserved primary. `rust/Cargo.toml:12–18` sets line-table debug info. `rust_build.rs::RustBuild` and `compiler_cache.rs` supply the build configuration. Preserve these policies and the independent cache deployment from PR #1469. Repository paths for the source symbols in this spec start at `rust/plangraph-cli/src/` for fast-check modules and `rust/worker-core/src/` for the pool, disk, build and worktree modules.
- EXPERIMENT. Before changing reclamation, run an isolated cold reference and a warm pair on the same admitted host, toolchain, profile and target filesystem. Use two committed heads with a source-only change in one fixture crate, its reverse dependency and an unrelated crate. Repeat the same pair three times using independently initialized slots, once per pair, and use Cargo fingerprint logging to record dirty units and reason. Record wall time by step, allocated bytes written or the existing host I/O counter with its scope, slot creations, lease wait, and compiler cache state. Keep the stable path if all warm second runs touch no unrelated crate or dependency and allocate no new numbered source checkout. Report inconclusive I/O measurements as missing. A cache hit does not establish Cargo freshness. Capture the command, both heads and the same telemetry around routine cleanup (`rust/plangraph-cli/src/fast_check_worktree.rs::slot_checkout`, `rust/worker-core/src/worktree/detached.rs::refresh_persistent`).

## State and ownership

- The numbered slot lease owns both the target and its sibling checkout through execution and child teardown. Preserve same-repository validation, dirty checkout refusal/recovery, and process-death release. Keep leased-slot handoff and ephemeral fallback semantics. A writer keeps its private target for its run and resume and seeds only from an idle slot (`rust/plangraph-cli/src/fast_check_target.rs::Held`, `rust/worker-core/src/worktree/detached.rs::refresh_persistent`, `rust/pg-spawnd/src/native_writer_cargo.rs::lease_cargo_slot` and `::end_cargo_target`).
- `disk_runtime.rs::post_run_cargo_using` currently gives routine cleanup a 75 percent target. Keep the configured cap as the routine target and trigger. Over the cap, use existing stale Cargo candidates first, retaining current dependency outputs whenever stale output suffices. Emergency pressure and pre-push reclaim retain their existing triggers and guards. Preserve active-build, symlink, mount, repo-protection and private-run boundaries. Print the existing report with actual reclaimed bytes. An interrupted trim is retried through those same guards and derives size from disk.

## Call paths

Exercise `plangraph fast-checks --head` using two real detached commits and a temporary admitted numbered slot. Take the normal Cargo preparation/build path. Cover the existing `pg-spawnd host post-run-cargo` entry through its `disk_runtime::post_run_cargo` function and the same disk fixtures used by hygiene (`rust/pg-spawnd/src/host_tools.rs:53–55`, `rust/worker-core/src/disk_runtime.rs:274–303`). Use the same checkout and Rust build setup on the work host.

## Reuse

Use `fast_check_queue.rs::resolve_with_cap`, the existing slot/checkout pair and `shared_target.rs::candidates` with the existing eviction and process guards. Reuse the stable-checkout fixture's Git helpers and the run-target and Rust build settings already tested by `rust/pg-spawnd/src/native_writer_cargo.rs`. Package-local fake process probes make cleanup assertions deterministic.

## Tests

- `routine_cleanup_keeps_warm_outputs_between_watermark_and_cap` drives `post_run_cargo_using` with current dependencies and stale candidates between the old watermark and cap. Base reclaims toward the lower watermark. At cap no routine eviction is required. Over cap require stale outputs to be evicted first and current dependencies and a leased slot to survive. Reuse the existing protected, busy and disk-pressure controls in `rust/worker-core/src/disk_runtime_tests.rs`.
- `same_slot_keeps_unrelated_crates_fresh_after_cleanup` drives two owned checks around routine cleanup and checks slot ID, identical source path, positive Cargo execution and absence of unrelated Cargo recompilation. Fit the isolated target above the old watermark and below the cap with a test-calibrated cap. On base, a pre-existing warm candidate in this interval is reclaimed. Exclude a cold first build and cache availability from the second-run assertions.

## Non-goals

Compiler-cache rollout, cache version selection, cold writer allocation, fleet placement policy and emergency disk thresholds remain owned by their existing items.

## Acceptance

Run the card command on a work host after reading the Rust build skill. Both named regressions must execute and pass. Publish the experiment inputs, sample results and retention decision in the implementation evidence. If the base passes the warm comparison and routine cleanup causes no attributable loss under the workload, retain the existing checkout design and report that result before making unrelated pool changes.

Planning estimate. 29,000 routing tokens.
