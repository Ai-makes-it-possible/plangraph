# FAST-CHECKS-REUSE-BUILDS-STABLE-SLOT-CHECKOUT

- plan_source. Keeper item `plangraph:FAST-CHECKS-REUSE-BUILDS-STABLE-SLOT-CHECKOUT`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `ea5cdbcb8e9938331904289a8f02560a897209665b11e6045af273ed012c535d`.
- tree SHA-256. `7435f09e6526d253e29ab1618d14943cb1af1049dbaad27070f864e918ac4651`.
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

Check out each committed head in turn and run `plangraph fast-checks --owned-worktree --base BASE` from that repository with the same comparison base and a temporary admitted numbered slot. The command resolves committed HEAD and takes the normal Cargo preparation/build path (`rust/plangraph-cli/src/fast_checks.rs::execute`). Cover `pg-spawnd host post-run-cargo` through its `disk_runtime::post_run_cargo` function and the same disk fixtures used by hygiene (`rust/pg-spawnd/src/host_tools.rs:53–55`, `rust/worker-core/src/disk_runtime.rs:274–303`). Use the same checkout and Rust build setup on the work host.

## Reuse

Use `fast_check_queue.rs::resolve_with_cap`, the existing slot/checkout pair and `shared_target.rs::candidates` with the existing eviction and process guards. Reuse the stable-checkout fixture's Git helpers and the run-target and Rust build settings already tested by `rust/pg-spawnd/src/native_writer_cargo.rs`. Package-local fake process probes make cleanup assertions deterministic.

## Tests

- `routine_cleanup_keeps_warm_outputs_between_watermark_and_cap` drives `post_run_cargo_using` with current dependencies and stale candidates between the old watermark and cap. Base reclaims toward the lower watermark. At cap no routine eviction is required. Over cap require stale outputs to be evicted first and current dependencies and a leased slot to survive. Reuse the existing protected, busy and disk-pressure controls in `rust/worker-core/src/disk_runtime_tests.rs`.
- Rename `post_run_trims_fifty_stale_build_variants_under_the_watermark_keeping_live_ones` to `post_run_trims_stale_build_variants_to_the_cap_keeping_live_ones`. Preserve the fixture's over-cap starting size, held-lease and active-process refusals, oldest-first checks, and live and sibling outputs. Assert the exact minimal oldest-first removal prefix that brings measured bytes to the cap, a final size at or below cap and above the old watermark, and the remaining stale variants still on disk. Keep the independent emergency-pressure assertions (`rust/worker-core/src/disk_runtime_tests.rs:554–630`).
- `same_slot_keeps_unrelated_crates_fresh_after_cleanup` drives two owned checks around routine cleanup. After the first check releases its lease, use its admitted target as the cleanup fixture. Give the unrelated crate a build script. Identify the compiled script and run units used by the first build, then backdate each unit directory and its descendants by two hours without changing sources, fingerprints or file contents. Add a newer sibling of the same crate and unit kind under the same Cargo profile, so the real warm unit is eligible under newest-per-kind retention. Confirm it survives a no-cleanup control with the same aging and is the oldest eligible victim. Calibrate the isolated target above the old watermark and at or below the cap. Assert base cleanup removes the eligible unit before the second check, with the resulting dirty crate in the fingerprint trace. On the implementation require the unit to survive cleanup, the same slot and source path to be used, the changed crate to build, and the unrelated crate to remain fresh. Keep compiler cache out of the freshness assertion (`rust/worker-core/src/shared_target.rs::candidates_until`, `rust/worker-core/src/disk_runtime.rs::shared_cache_levels`).

## Non-goals

Compiler-cache rollout, cache version selection, cold writer allocation, fleet placement policy and emergency disk thresholds remain owned by their existing items.

## Acceptance

Run the card command on a work host after reading the Rust build skill. Both named regressions and the updated cap control must execute and pass. Publish the experiment inputs, sample results and retention decision in the implementation evidence. If the baseline shows that the aged test unit is ineligible, fix the fixture before drawing a conclusion. Preserve the existing checkout design unless the measured comparison identifies a defect.

Planning estimate. 29,000 routing tokens.
