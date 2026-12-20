# FILESYSTEM-DISK-ALERTS

plan_source: Keeper digest, replan slice 9, D-6826, D-6887, D-6917, D-6920 and D-6921.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 674b76650ccade0c134cd00b24a568385690e2a778cd000c8906cd256454845f

tree SHA-256: 08c8e83c24fbc5b410e993e397d2693a7d2b456cd275c00e155873914cbed174

evidence_after_deploy: Exercise one measured and one legacy bare crossing through the installed watchdog and verify queue and delivery readback with synthetic data.

## Objective

Deliver one top-five consumer alert for each measured filesystem crossing, with a fail-safe bare alert for older inputs.

## Decision sources

At base, rust/worker-core/src/bin/flow_watchdog_hosts/disks.rs::row already groups keyed samples by canonical host and device, ranks five unique directories in Group::top, and uses exact Unix device keys for the local watermark. mod.rs::retained keeps absent devices active and mod.rs::messages allows a late measured alert after a bare alert. The threshold is strictly above 85 percent. Keep the existing release and installation decisions D-6917, D-6920 and D-6921. Snapshot production for the fleet remains HOST-DISK-SNAPSHOT-PRODUCER.

## State and ownership

Validate each keyed observation at the watchdog intake. Device strings must be nonempty and have no leading or trailing whitespace or control characters. Finite percentages must be in 0 through 100. An invalid keyed observation is unavailable and cannot recover an active crossing or fall through to legacy percentages. Preserve explicitly empty keyed arrays as coverage of zero concrete devices. For legacy samples, use the existing per-alias and fallback rules. Correlate delayed consumers only to their device. When a previously recorded recovery exists, accept local measurements only if measured later. Retain the active measured key across missing consumers and reconcile outstanding notifications using the existing durable queue and recovery keys.

## Call paths

Use the existing Host::validate in rust/worker-core/src/bin/flow_watchdog_hosts/mod.rs and the flow-watchdog binary's snapshot observation path. Validate each input row before applying any crossing changes. Keep previous state on an unusable snapshot through the existing retain path. Preserve host identity names, alias deduplication and the Windows legacy path where device lookup is unavailable.

## Reuse

Keep disks.rs::Group::top for tie order and duplicate paths, local.rs::watermarks and record_recoveries, and transitions.rs::reconcile, settle and same_event for delivery. Never copy a directory list onto another filesystem.

## Tests

- flow_watchdog_hosts::invalid_keyed_sample_cannot_settle_a_crossing drives the binary with a first keyed alert, an invalid cold sample and a later valid threshold recovery and re-cross. Assert queue dedupe and the new transition only after real recovery.
- flow_watchdog_hosts::malformed_device_never_attaches_unrelated_consumers exercises an empty or malformed device and out-of-range samples plus a good keyed or legacy snapshot. Keep the existing Unix root-only, two-alias, delayed measurement and Windows bare-alert fixtures green.

## Non-goals

Producer rollout and directory scanning changes belong to separate items.

## Acceptance

Run the card command. Verify an 86 percent fixture reports exactly the five ranked paths from its device, that a missing or invalid sample cannot settle the crossing, and that recovery at exactly 85 percent permits a later alert.
