# Host sync canary admission and inbox lock contention

plan_source — Supplied HOST-SYNC-TIMER-CANARY-FIRST item contract for sb10-1102, ordered on 21 December 2026. D-7347 and D-7348.

base commit — `38e38aaee`

card SHA-256 — `f756a77cb26dbf2fd7cd32b91e645eb9c9bc3124c2136423c57e777979c28392`

tree SHA-256 — `a9918a980378ecfbf793f4defbda417389b67e1d5754a9a7a808ea6937597390`

evidence_after_deploy — On the next release capture follower journal deferrals before the canary's clean receipt, then the follower successes. Capture one controlled inbox lock collision and its wait line without a release failure.

## Objective

Preserve exact-revision canary rollout and report a busy oversight inbox as a wait without changing the release outcome.

## Decision sources

The existing landed version of this spec verifies deferral through the shipped service. Retain that canary behavior and extend the contract for the later inbox incident. `rust/plangraph-cli/src/host_sync_release/rollout_preflight.rs::Cycle::run` checks the configured canary against the exact candidate through `rust/plangraph-cli/src/host_sync_release/rollout.rs::receipt`. Missing `canary` in the config is a named refusal with a remedy to set it to the registered canary. Use the existing validated config and default policy location.

## State and ownership

The inbox owns its existing lock and bounded acquisition. Preserve `io::ErrorKind::WouldBlock` from the lock operation to the release observation caller as a typed outcome. For contention after the existing wait, emit `WAIT host-sync inbox: busy` and preserve the cycle's existing status, receipt, rollback and bad-marker decisions. Only contention from the inbox lock acquisition maps to WAIT. A filesystem or persistence error keeps its failure diagnostic and never gains release-classification authority. Keep a typed busy error separate from a successful write, so existing recovery short-circuits on an unwritten finding and callers that return errors preserve their contract. No lock is taken for a canary defer.

## Call paths

- E1. Shipped host-sync timer command. `deploy/systemd/plangraph-host-sync.service` runs the same release preflight. Extend `rust/plangraph-cli/src/host_sync_release/rollout_config.rs::Config::validate` and `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs::read_config` to give a named missing-canary remedy.
- E2. Host-sync inbox observations. Classify recovery and failure writes in `rust/plangraph-cli/src/host_sync_release/rollout.rs::Cycle::finish_cycle` and `rust/plangraph-cli/src/host_sync_release/rollout.rs::Cycle::finding`, and both staged and promoted process-reader observations in `rust/plangraph-cli/src/host_sync_release/process_reader.rs:100` and `rust/plangraph-cli/src/host_sync_release/process_reader.rs:145`. Handle the configuration-failure write in `rust/plangraph-cli/src/host_sync_release/rollout_cli.rs:115` and the profile-drift write in `rust/plangraph-cli/src/host_sync_profile.rs:283` through the same typed diagnostic. Configuration retains its error and exit status. Profile drift retains its DRIFT lines and stays non-blocking. Reader staging and promotion retain their existing statuses.

## Reuse

Use `rust/plangraph-cli/src/atomic.rs::lock`, `rust/plangraph-cli/src/oversight/inbox.rs::Store::edit` and `rust/plangraph-cli/src/oversight/release.rs::release_observation` as the one inbox path. Preserve the existing finding identity and deduplication. Add one shared inbox diagnostic for the host-sync callers. Keep the other inbox edit users on their existing result contract by carrying the structured lock error only through the release/profile observation adapter.

## Tests

- X1 · E1 · B1 · changed · `rust/plangraph-cli/tests/host_sync_rollout/timer_canary.rs` · `timer_waits_for_exact_canary_receipt_on_each_follower`. Retain the two-follower exact receipt fixture. Add an absent config field case that checks the named remedy and readback proves no mutation.
- X2 · E2 · B2 · new · `rust/plangraph-cli/tests/host_sync_rollout/timer_canary.rs` · `timer_reports_inbox_contention_without_failing_a_good_sync`. Hold the real inbox lock from another process through the bounded interval. Assert the installed revision, healthy receipt and zero exit with a WAIT line. Repeat with an invalid inbox path and require a real inbox error diagnostic.

- X3 · E2 · B3 · new · `rust/plangraph-cli/tests/host_sync_rollout/timer_canary.rs` · `timer_config_refusal_keeps_its_status_when_the_inbox_is_busy`. Hold the same inbox lock while the shipped command reads invalid configuration. Assert the configuration error and exit status persist, with a WAIT inbox diagnostic and no receipt or release failure marker.
- X4 · E2 · B4 · changed · `rust/plangraph-cli/src/host_sync_profile.rs` · `profile_report_does_not_propagate_a_broken_inbox`. Retain the corrupt-storage assertion, then add a real lock collision. Assert a typed busy outcome and the shared WAIT diagnostic while profile processing remains non-blocking.
- X5 · E2 · B5 · new · `rust/plangraph-cli/src/oversight/inbox_tests.rs` · `release_observations_distinguish_lock_contention_from_invalid_storage`. Exercise recovery, failure and staged/cleared reader observation calls against a real held lock and invalid storage. Assert each maps through the same formatter, and that contenders do not mutate the inbox.

## Non-goals

This slice leaves receipt storage, canary topology, release checks and schema-hold policy with their current owners.

## Acceptance

B1 covers canary immediate admission, both follower cases and explicit missing-config refusal. B2 covers the successful timer collision and permanent persistence faults. B3 retains the configuration refusal, B4 retains profile drift reporting, and B5 pins typed outcomes in both reader and release observation paths.

For implementation, record the deploy step in `changelog.d/host-sync-timer-canary-first-followup.md`. Run the card check command on the designated work host.

## Open questions

- Q1. Should a busy inbox observation be logged as a bounded WAIT only, or queued for reliable later delivery? Default is the existing bounded attempt followed by WAIT, as the incident permits. Durable retry requires a separate finding replay contract.
