# LE-WS-CPU-AND-DISK-SPENT-ON-DUPLICATE-RUST-BUILDS

- plan_source. Keeper item `plangraph:LE-WS-CPU-AND-DISK-SPENT-ON-DUPLICATE-RUST-BUILDS`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `c8ed49ea4116cdc4f56cc2cdeb55f3855d46c357634843e78edec1db5df51d0b`.
- tree SHA-256. `73d822a5a8dcdf475d4435a0a2d2a5fbb92568b3f1d71ffe823ab6edc4e5e872`.
- evidence_after_deploy. Attach the matched trials and adoption decision to the item, including compiler cache stats, target bytes, CPU and wall times, result parity and concurrent lock waits.

## Objective

Measure cold and warm Cargo time and storage on one work host, and determine which existing or proposed host settings meet the item's adoption threshold.

## Decision sources

- EXPERIMENT under rule 3.76 (D-6747, router/DECISIONS.md:140). The digest's 99% CPU and approximately 246 GiB across 36 targets explains the original hypothesis. Use the digest's 30% reduction in median cold CPU seconds or target GiB, with identical test results and no shared lock queue, as the adoption threshold.
- Retire the assumption that stock dev builds use full debuginfo or that the cache has yet to land. At e75569ca3, rust/Cargo.toml:10–18 already uses line tables for workspace and dependencies. The host cache has a systemd service, explicit wrapper and live stats verification (deploy/systemd/plangraph-sccache.service:7–20, rust/worker-core/src/compiler_cache.rs::stats). The item lists #1475 and earlier merged slices. D-7272 (router/docs/decisions-log.md:22 in the pinned data checkout) keeps host cache work separate from CI, which needs its own PR after host measurements. Rule 3.115 requires build reuse.
- Measure the effective current writer and review baseline first on shared main's exact experiment SHA. Separately reproduce the historical full-debug, no-wrapper setup with command-local overrides only. Compare A (line tables with no wrapper), B (A plus sccache with incremental disabled), C (normal leased target pool), and the current host configuration. Use the existing host profile compiler and lockfile. Record whether the production seat path actually uses each option and do not claim adoption from an artificial-only path.

## State and ownership

Use disposable owned worktrees, targets and an experiment-scoped cache namespace. Never clear another lane's live cache. For each variant run three matched rounds on the same host and source, alternating order. Run each round's serial cold then warm build with `cargo test --no-run --locked`, plus a second independent worktree with a cold target and deliberate warm compiler cache for B. Run one paired overlap under separate physical target leases per candidate to check lock contention. Build deadlines use the existing bounded runner. Drop leases on exit, preserve incomplete rows as failures, and keep raw measurements until the keeper record includes a reproducible summary.

## Call paths

Add a report-only CLI command using the existing Rust build configuration and compiler-cache tooling. Record wall seconds, process-tree user plus system CPU seconds, allocated target bytes, cache request and hit counters, lock wait, build exit and unchanged test-result counts from the same bounded selected suite. Report when any input is absent, when load invalidates pairing and when parity fails. A failed or incomplete run cannot recommend adoption. Rollout of any still-unadopted config is a separate measured host change.

## Reuse

Reuse rust/worker-core/src/rust_build.rs::RustBuild, compiler_cache.rs and cargo_pool.rs, including separate physical lease ownership and effective environment, and the native writer command wiring. Keep the existing profile and wrapper intact while collecting evidence.

## Tests

- `build_cache_experiment_emits_paired_results_and_preserves_targets` drives the CLI with fixture commands through two worktrees, lock/lease isolation, replay and interrupted cleanup.
- `build_cache_experiment_recommends_only_measured_parity` tests threshold equality and miss, CPU and disk wins independently, nonidentical test results, incomplete paired data and new lock waits. A fixture report cannot change production or CI settings.

## Non-goals

A CI profile change, a replacement compile cache and blanket changes to Cargo settings are outside this item. Follow D-7272 for any later CI trial.

## Acceptance

Run the Rust fixture, record the one-host matrix and include the numbers and adoption disposition in the keeper item. Existing defaults supported by measurements can be recorded as retained. Regressions or missing measurements stay open.
