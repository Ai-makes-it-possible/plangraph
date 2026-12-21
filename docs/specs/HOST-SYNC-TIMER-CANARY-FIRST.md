# Host sync canary admission and inbox lock contention

plan_source — Supplied HOST-SYNC-TIMER-CANARY-FIRST item contract for sb10-1102, ordered on 21 December 2026. D-7347 and D-7348.

base commit — `38e38aaee`

card SHA-256 — `b25c5f737b6f59b1f4b78cb0295b3d290f5541d7a522c374a7d41121dc59b617`

tree SHA-256 — `c0bc55dd29fd7e2c12debc96281e20926614dc18369533d2e19241e9bb6a341a`

evidence_after_deploy — On the next release capture follower journal deferrals before the canary's clean receipt, then the follower successes. Capture one controlled inbox lock collision and its wait line without a release failure.

## Objective

Preserve exact-revision canary rollout and report a busy oversight inbox as a wait without changing the release outcome.

## Decision sources

The existing landed version of this spec verifies deferral through the shipped service. Retain that canary behavior and extend the contract for the later inbox incident. `rust/plangraph-cli/src/host_sync_release/rollout_preflight.rs::Cycle::run` checks the configured canary against the exact candidate through `rust/plangraph-cli/src/host_sync_release/rollout.rs::receipt`. Missing `canary` in the config is a named refusal with a remedy to set it to the registered canary. Use the existing validated config and default policy location.

## State and ownership

The inbox owns its existing lock and bounded acquisition. Preserve `io::ErrorKind::WouldBlock` from the lock operation to the release observation caller as a typed outcome. For contention after the existing wait, emit `WAIT host-sync inbox: busy` and preserve the cycle's existing status, receipt, rollback and bad-marker decisions. A filesystem or persistence error keeps its failure diagnostic and never gains release-classification authority. No lock is taken for a canary defer.

## Call paths

- E1. Shipped host-sync timer command. `deploy/systemd/plangraph-host-sync.service` runs the same release preflight. Extend `rust/plangraph-cli/src/host_sync_release/rollout_config.rs::Config::validate` and `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs::read_config` to give a named missing-canary remedy.
- E2. Host-sync inbox observations. Classify recovery and failure writes in `rust/plangraph-cli/src/host_sync_release/rollout.rs::Cycle::finish_cycle` and `rust/plangraph-cli/src/host_sync_release/rollout.rs::Cycle::finding`, and both staged and promoted process-reader observations in `rust/plangraph-cli/src/host_sync_release/process_reader.rs:100` and `rust/plangraph-cli/src/host_sync_release/process_reader.rs:145`.

## Reuse

Use `rust/plangraph-cli/src/atomic.rs::lock`, `rust/plangraph-cli/src/oversight/inbox.rs::Store::edit` and `rust/plangraph-cli/src/oversight/release.rs::release_observation` as the one inbox path. Preserve the existing finding identity and deduplication.

## Tests

- X1 · E1 · B1 · changed · `rust/plangraph-cli/tests/host_sync_rollout/timer_canary.rs` · `timer_waits_for_exact_canary_receipt_on_each_follower`. Retain the two-follower exact receipt fixture. Add an absent config field case that checks the named remedy and readback proves no mutation.
- X2 · E2 · B2 · new · `rust/plangraph-cli/tests/host_sync_rollout/timer_canary.rs` · `timer_reports_inbox_contention_without_failing_a_good_sync`. Hold the real inbox lock from another process through the bounded interval. Assert the installed revision, healthy receipt and zero exit with a WAIT line. Repeat with an invalid inbox path and require a real inbox error diagnostic.

## Non-goals

This slice leaves receipt storage, canary topology, release checks and schema-hold policy with their current owners.

## Acceptance

B1 covers canary immediate admission, both follower cases and explicit missing-config refusal. B2 covers the collision without false release failure and retains observability of permanent persistence faults.

For implementation, record the deploy step in `changelog.d/host-sync-timer-canary-first-followup.md`. Run the card check command on the designated work host.

## Open questions

- Q1. Should a busy inbox observation be logged as a bounded WAIT only, or queued for reliable later delivery? Default is the existing bounded attempt followed by WAIT, as the incident permits. Durable retry requires a separate finding replay contract.
