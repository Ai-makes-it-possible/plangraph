# POOL-WINDOW-READOUT

plan_source: supplied keeper digest for plangraph:POOL-WINDOW-READOUT
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 06563fdfdde519ef852e28ce55c8d4c8f3afcc121022ce51325db110ad75e1cb
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Record a redacted live quota-pool JSON sample with observation times, resets, cohort coverage and a default quota smoke result.

## Objective

Verify that the existing quota command reports current observed ChatGPT pool usage and pace by window.

## Decision sources

D-6826, D-6873 and D-6908 cover the readout slice. The merged readout is present at `rust/plangraph-cli/src/feeder/quota.rs::run_status` and `rust/plangraph-cli/src/feeder/pool.rs::pool_use_samples`. Use the pinned base behavior and the read-only quota source. Superseded lane patches provide historical context.

## State and ownership

Read one observation set. Select the newest parseable instant per provider, identified account and window before checking usable usage, future or stale time, reset and window bounds. A rejected recent row cannot expose old usage. Aggregate only the usable cohort, with account-specific reset and elapsed fraction. Use an earliest reset for display and preserve the observed, usable and unidentified counts. With no roster coverage the full pool is unknown. Missing coverage, unknown length and no usable inputs retain their existing null or unknown output. The readout owns no runtime scheduling state.

## Call paths

`plangraph quota` retains the default view. `plangraph quota pool` always emits JSON with observation time, usage, reset and pace data. `feeder::pool::run_pool` accepts either no extra arguments or `--db PATH`. Use the installed controller command with its normal local quota source; redact account IDs before attaching evidence.

## Reuse

Use `feeder::quota::run_status`, `feeder::pool::run_pool`, and the existing `quota_snapshots` adapter. Preserve the legacy account-identity aliases and precision tested by the integration suite.

## Tests

Run the landed Rust `quota_pool`, `quota_pool_time` and `quota_status` integration tests. They cover invalid newest usage eclipsing an older usable row, staggered resets, future and stale observations, partial and unavailable inputs, and default command behavior. These are regression checks on code already in the base.

## Non-goals

Collector and dispatch behavior, and treating observed accounts as a complete pool roster.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test quota_pool --test quota_pool_time --test quota_status`. Capture `plangraph quota pool` and confirm fresh window coverage or an explicit unknown reason. Keep deploy evidence open if every configured window remains unobserved.
