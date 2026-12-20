# OG-MEM-SYNC

plan_source: supplied keeper digest for plangraph:OG-MEM-SYNC and the installed scanner contract
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 0208c78acefb337ecaa558e9d83fbe7afe093488fc9ce6f2ee98dabdbbd8cd81
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Attach a redacted scheduled-run status and independent recall for a new file and a subsequent edit.

## Objective

Verify that the scheduled Rust scanner saves later memory files and edits through the verified import writer.

## Decision sources

D-3811 authorizes automatic capture. The base already implements this slice in `rust/og-memory/src/sync.rs::run` with a disabled-by-default Rust scanner. `deploy/manifest.toml:132` declares the installed timer. Use the timer's quarter-hour schedule and the existing activation flag. Treat the keeper deploy mark as a pointer to evidence to read back.

## State and ownership

The scanner holds its local file lock through verified import and state writes. Its key is project directory plus file name. `State::record` advances a content hash after a verified or reconciled duplicate result. Content refusals stay visible after three attempts for an unchanged hash. Transport failures are retried on later ticks and contribute to oldest-pending age. Unresolved project directories remain pending until a mapping exists. A crash after a committed write can replay through idempotent import. Retain the same source actor across edits. Leave source files in place.

## Call paths

Use the installed `og-memory sync` invoked by `deploy/systemd/og-memory-sync.service`, `sync-status` for lag, and a second configured reader for recall. Use a disposable approved project and harmless fixture text. Observe successive timer ticks after creating and editing the fixture. Use `sync-disable` to restore the prior disabled state if it was enabled for verification. Record current graph evidence before any dependent activation.

## Reuse

Use `rust/og-memory/src/import.rs::import_dir`, `rust/og-memory/src/sync.rs::State`, and `rust/og-memory/src/sync_tests.rs` for the existing verification and recovery coverage.

## Tests

Run `later_files_and_edits_are_picked_up_without_session_action`, `outage_keeps_the_checkpoint_shows_lag_and_recovers`, `crash_after_receipt_reconciles_as_duplicate_on_the_next_run`, and `concurrent_scan_is_refused_while_the_lock_is_held` through the existing scanner suite. These are baseline verification because the implementation is already present.

## Non-goals

Graph delta or partial-pull transport changes, legacy device sync activation, and new scheduler or writer code.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p og-memory sync`. Attach two scheduled status samples and independently verified graph receipts for the initial import and the edit. Confirm a third tick produces no duplicate active record and reports no pending fixture. Record any deployment gap for disposition before closing.
