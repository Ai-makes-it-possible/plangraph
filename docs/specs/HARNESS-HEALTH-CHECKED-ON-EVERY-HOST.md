# HARNESS-HEALTH-CHECKED-ON-EVERY-HOST

plan_source: Keeper digest and operator harness health requirement. Existing review-only scheduled liveness is the starting point.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 0c1fa47d742daf783c0c7ae362ef63bafcac6ea3435d654f04ec72a9a9d24e3c

tree SHA-256: decda519b854d418a51b2487222e26c5dc412e63562b797998e7fe9cf8b70e7b

evidence_after_deploy: Record two consecutive scheduled inventory passes and one controlled failure and recovery on each registered writer and review host. Read back routing decisions and attended findings.

## Objective

Give each registered work host fresh version, login, smoke-turn and update-drift evidence for every configured writer or reviewer harness and leg.

## Decision sources

The current deploy/systemd/plangraph-review-probe.service calls the Python review-only probe. src/plangraph/spawner/leg_probe.py::probe_many uses registered role legs and booking rules. Build the native expected inventory from the same live registry, expanding allowed role legs per host and preserving model, harness and provider identity. Query versions through the production executable discovery path. Compare to the operator-pinned minimum and installation target in trusted host-sync policy. Fetch newest stable release metadata from the official source at most daily and record checked time. An unreadable release source is unknown and the installed minimum remains authoritative. A newer release is drift. A version below the minimum is unavailable. Auth is a bounded harness-specific status check, followed by a fixed synthetic turn using the role and leg adapter used at launch. Repository review smoke must witness a harmless tool call. A different served leg cannot prove the requested leg healthy.

## State and ownership

Use one due-run lock per canonical host and atomic observations keyed by host, harness, role and leg. Publish measured_at, current/minimum/latest versions, auth/smoke/drift statuses and a sanitized reason code. Publish after each bounded probe so one timeout leaves other coverage visible. Reuse leg-state bookings with host qualification and expiry, keeping provider quota independent. The existing LegAdapter gets one native invocation for the replaced local-health projection. Book downtime on the affected host only and clear it after fresh matching success. A due pass older than twice the interval is unknown. Use isolated probe profiles and the existing redact/capture conventions. Auth output and subprocess command lines stay out of the evidence.

## Call paths

Move the existing review probe unit to native pg-spawnd harness-health for both writer and review. Retain the 15-minute cadence, jitter, single-instance and bounded execution. Rotate pending probes fairly when their total time budget is exhausted and report uncovered entries on that pass. Deploy to every registered writer/reviewer host through deploy/manifest.toml and equivalent native Windows task. The normal route probe reads scoped leg-state evidence and the attended oversight check opens deduplicated signals for version floor failure, login failure, smoke failure, excessive staleness and update drift. The show command reads only. An approved host-sync rollout updates executables and gets post-install readback through the same probe path.

## Reuse

Use adapters and supervision in rust/worker/src/harness.rs, native bounded capture in rust/worker-core/src/live_probe.rs, current registered-leg inventory, and host-sync rollout health. Preserve the manage-key presence check and booking contracts in docs/spawner-leg-state.md.

## Tests

- harness_health::host_local_auth_failure_does_not_book_the_other_host drives the timer CLI and production route readback for two hosts with the same model.
- harness_health::probes_exact_role_and_leg_and_detects_version_drift uses fake executables for all four harnesses. Assert version and auth checks, bounded smoke, rejection of a silently served fallback, oldest-version refusal, latest-unknown coverage and scheduled recovery.
- harness_health::timer_retains_partial_coverage drives the shipped argv, overlapping timers and one timeout, and verifies unrelated fresh observations, attended output and output redaction.

## Non-goals

Manual installers, automatic upgrades, provider-wide outages inferred from one host, and real review seats during probes are outside this slice.

## Acceptance

Run the card command and deployment checks. Show expected host/role/leg coverage, a routing refusal confined to one host and attended recovery after approved host sync.
