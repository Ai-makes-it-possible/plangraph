# CARGO-REUSE-CONTROLLED-LANE-COMPARISON

- plan_source. Supplied keeper digest for `plangraph:CARGO-REUSE-CONTROLLED-LANE-COMPARISON`.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `530fee75c8121036dfaccc78c51badb477e2679595bd02958a125c03864c880f`.
- tree SHA-256. `8ca23b44338fd72e6e4b47c46ec0d39038ffe9b97e22605a86b1ee9ece653205`.
- evidence_after_deploy. Attach the prospective plan, raw timing and sample manifests plus a separate deployed writer and seat trace. Include the outcome for each comparison even if the result is inconclusive.

## Objective

Measure Cargo build reuse with baseline, line tables, sccache and target pooling under matched host and commit conditions and verify deployed writer and seat behavior.

## Decision sources

The digest reports unmatched historical hosts and load. Use `rust/plangraph-cli/tests/sccache.rs::measure_sccache_across_worktrees` as the experiment entry point to extend. `rust/worker-core/src/cargo_pool_command.rs::configure_build_command` is the target-pool command path. `docs/host-tools.md:50` documents the managed compiler cache, and D-7272 keeps this host build-cache investigation separate from hosted CI.

## State and ownership

One authorized build host, one exact commit, identical clean worktrees and pinned Cargo/Rust toolchain, lockfile, dependency cache, target filesystem and command for all cells. Hold the experiment's exclusive build slot and keep all disposable targets, leases and compiler caches under one run-owned scratch directory. Pre-fetch dependencies before timing and preserve those inputs across cells. Use the managed pool mechanism against an isolated pool root and a run-owned sccache instance with separate sockets and stats, leaving deployed cache state alone. Release each lease before the next sample. An aborted run records the partial sample and leaves deployed workers eligible.

## Call paths

Use one writer representative command and one seat representative command copied from the deployed argv, pinned with test IDs and feature flags. For each workload run three blocks, rotating arm order. Each arm executes cold, then warm in the same target and warm in a fresh checkout. Baseline uses a dedicated target, the normal profile and wrapper off. The line-table arm changes only debug info to line-tables-only. The compiler-cache arm changes only the wrapper and cache state. The pool arm changes only target acquisition and uses the normal profile with wrapper off. For each block and arm clear only scratch caches before cold. For warm-across-checkout preserve the arm's cache and apply its normal target-selection rule, recording actual target/lease identity. Log elapsed seconds including lease wait, CPU seconds, peak RSS, build artifact size, compiler hit/miss counters, test counts, outcome, host load and disk free before and after. Predeclare the exclusive-slot and load criteria and record every exclusion. Compare paired times within blocks by workload and cache state, with sample sizes and spread. Verify normal deployed writer and seat receipts for the same command families after the controlled run. Label those observations separately and record their workload mix and cache settings.

## Reuse

Extend the Rust integration harness and reuse existing Cargo pool acquisition, host build telemetry and sccache stats through their current implementations.

## Tests

`controlled_lane_fixture_checks_matrix_and_failed_samples` exercises the driver with a recorded executor and fake lease/cache inputs. Assert the block and variant order, identical command identity, isolated scratch state, reported warm hits, incomplete block disposition and a released lease on failure. The live test is ignored in ordinary CI and requires explicit host invocation.

## Non-goals

Changing default cache settings, cleaning deployed caches, or interpreting different machine/load measurements as a causal comparison.

## Acceptance

Run the card test. On the assigned host run the named ignored integration experiment with the pre-registered manifest and retain every command result. Attach raw samples, the paired summaries, guardrails, and writer and seat evidence to the keeper item. A slower or inconclusive result is valid evidence.
