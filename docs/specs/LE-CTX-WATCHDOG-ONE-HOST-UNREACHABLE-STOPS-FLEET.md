# LE-CTX-WATCHDOG-ONE-HOST-UNREACHABLE-STOPS-FLEET

plan_source: Keeper digest and D-6817. Router rule 7.9 at router/DECISIONS.md:256, amended by D-7179, governs continued local recovery and the enabled timer.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: fd2b494f0860e076d25922c24ade469dcd247d7b2f75391237f9a6b14a50e98a

tree SHA-256: 1edf62f21b734d11cdf4bedb8edc994c8c23afe2a89d2e6925b7bff21cae9eba

evidence_after_deploy: On an approved two-host canary, observe exit 0 and reachable recovery across a simulated remote outage, one outage alert and a still-enabled timer.

## Objective

Keep context-watchdog decisions running for reachable hosts while suppressing absence inferences for each unavailable host.

## Decision sources

The service template currently runs Rust `watch-stalled` before delegating apply to the data checkout (`deploy/ctx-watchdog/ctx-watchdog.service.in:7–9`). The current data checkout already has a partial-outage branch at `router/bin/ctx-watchdog::run_pass` and an outage tracker at `::note_unverifiable_hosts`. Port these effects to Rust under rule 9.14 and D-7207. Rule 7.9 keeps quota pause, the reliable timer and local required-role recovery. D-6817 sets the per-host scope of absence.

## State and ownership

The timer owns the pass and serializes it with a nonblocking pass lock. Represent each host as a complete roster, remote unavailable, or fatal observation failure. Only a complete roster provides absence. A trusted local failure, bad roster or unrelated transport/configuration error is fatal. Save per-host outage markers atomically under the existing watchdog state root. One pending alert per outage has a stable ID, persisted before dispatch and retried with that ID until accepted. Clear the marker only after a valid complete roster on that host. Dry runs calculate outcomes without state, alerts, or launch side effects.

## Call paths

Switch the installed timer service to the Rust apply command while retaining the quota condition and stalled-tool precheck. Read the known host roster and configured required-role placement. For remote unavailability alone, process every valid row, allow cap/stall and successor checks on its host, recover locally assigned missing roles on proven local absence, and skip recovery/dead inference for unknown hosts. A role whose previous or configured location is unavailable stays unknown unless the existing ownership proof establishes an independently recoverable local role. Repeat the same host-specific checks for a confirmation read before acting. Return 0 after a partial-outage pass, and 1 for fatal failures. No unit-breaker wrapper on the canonical unit.

## Reuse

Reuse the role list in `session/restart/cli.rs::required_roles`, Rust liveness/replacement/launch checks in `session/restart/lifecycle.rs`, and the established context and ready-marker semantics from the legacy pass. Use the deploy manifest's context service entry for distribution.

## Tests

- `remote_outage_preserves_reachable_recycle_and_local_recovery` drives the installed command with one remote failure and two complete rosters and asserts recorded actions, no absence for the unknown host and exit 0.
- `context_watchdog_alerts_once_until_a_verified_recovery` drives two ticks, a restart, recovery, then a second outage, asserting one alert per outage.
- `mixed_roster_faults_fail_the_context_pass` combines remote unavailability and local/invalid roster failure and asserts exit 1 with no unsafe recovery.

## Non-goals

Fleet placement and context caps retain their existing policies. The data-repo Python receives no new logic.

## Acceptance

Run the card check. Read back the installed service and timer, then attach the canary's per-host decisions and outage transitions.

Integrate the timer and manifest changes with the readiness manifest edit and the shared lifecycle work with child handoff.
