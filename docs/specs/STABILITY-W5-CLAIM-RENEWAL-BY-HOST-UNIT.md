# STABILITY-W5-CLAIM-RENEWAL-BY-HOST-UNIT

- plan_source. Supplied item contract in spec batch sb6. November 27 stability plan, LE-ORCHESTRATOR-CLAIMS-LAPSE-WITHOUT-HEARTBEAT, EXEC-PHASE-LEASE and LANE-GUARD-STARTED-CLAIM-PHASE. SHA-256 of the supplied title 4291d4cd985d7fd487aaa0bc97423fdc0f9c1c0c0be3c61345249eb9bdf30f63
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. a784418a98e3647c7ed79e246a1e123eadee1d51a65d411f8b052bd99f10006e
- tree SHA-256. 26de5a1301bfae375f61f299850ede17f837b4b168ae8c489fb439e7709c58c3
- evidence_after_deploy. Over seven covered UTC days record zero lapsed claims backed by live runs and a successful last run within the approved interval for each role unit. Include alert and expiry observations.

## Objective

Renew each current orchestrator claim backed by an exact live run through an independently scheduled host unit.

## Decision sources

Keeper store_verbs.py::heartbeat_batch owns principal/epoch checks. store_reap.py owns expiry. ORCH-CLAIM-HEARTBEAT-LIVE-ROSTER owns the shared Rust command, exact owner liveness and its integration tests. Treat its merged implementation as a hard prerequisite. Reconcile LE-ORCHESTRATOR-CLAIMS-LAPSE-WITHOUT-HEARTBEAT with that command and supersede its competing singleton unit proposal with this card's role instances before dispatch. A role instance renews eligible claimed items only when the current authenticated principal, Keeper epoch, roster binding and positive exact owner-run liveness match. An ended or unreachable run supplies no positive renewal evidence. A PR-only continuation is governed by the existing child's PR rules and needs an explicit decision before it can count under this live-run item. EXEC-PHASE-LEASE and LANE-GUARD-STARTED-CLAIM-PHASE retain separate checks.

## State and ownership

Host units run outside the orchestrator session and survive session restarts. Each role owns its configured authenticated principal, current roster and evidence. Keeper owns lease mutation; no local service extends expiry. Reread fresh owner, epoch and run evidence per tick, chunk by the existing Keeper bound and report partial or unavailable outcomes individually. Do not revive stale epochs or treat failed transport as success. Freshness alerting keys on role and scheduled interval, persists last successful tick separately from last attempted tick, and deduplicates alerts until recovery.

## Call paths

- E1. Extend the installed plangraph claim-heartbeat command from ORCH-CLAIM-HEARTBEAT-LIVE-ROSTER through its existing native CLI entry. Its role instance validates the configured principal, exact live-run identity and per-item epoch before the existing heartbeat-batch call.
- E2. Start the role-scoped native command from one new template service/timer pair. Add both templates and their matching manifest entry in the same change. Retire any earlier schedule for that same principal with authorization before enabling the replacement.
- E3. Expose last scheduled, attempted and successful renewal evidence to the existing oversight freshness path and report lapsed-live joins for the seven-day observation.

## Reuse

ORCH-CLAIM-HEARTBEAT-LIVE-ROSTER owns the command and integration harness at rust/plangraph-cli/tests/claim_heartbeat.rs. This card extends that landed command and tests, adds the role templates and adds the first oversight freshness module. LE-ORCHESTRATOR-CLAIMS-LAPSE-WITHOUT-HEARTBEAT must acknowledge the shared owner and coordinate singleton scheduling before dispatch. Verify the predecessor's mappings and sequence deploy/systemd/README.md after FEEDER-QUOTA-PUSH-TIMER.

## Tests

- X1. E1, changed. cargo target claim_heartbeat::live_children_survive_orchestrator_session_restart. Asserts B1's result. Drive the real Rust heartbeat command before and after session restart with the same exact live child. A dead or unverifiable owner is left to expire; stale epochs cannot renew or complete.
- X2. E2, changed. cargo target claim_heartbeat::role_timer_uses_single_heartbeat_command. Asserts B2's result. Read the unit fixture, role identity and the selected child command and exercise one authenticated call across two role fixtures.
- X3. E3, changed. cargo target plangraph_cli::claim_heartbeat_alerts_once_after_missed_interval. Asserts B3's result. New oversight fixture advances a clock past the configured interval, alerts per role once, distinguishes failed ticks and clears only on verified successful readback.

## Non-goals

Expanding Keeper lease duration, granting new claim authority and changing EXEC-PHASE-LEASE or reaper rules are outside scope.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test claim_heartbeat && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test deploy_manifest && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib claim_heartbeat_alerts_once_after_missed_interval`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive the real Rust heartbeat command before and after session restart with the same exact live child. A dead or unverifiable owner is left to expire; stale epochs cannot renew or complete. | X1 |
| B2 | E2 | Read the unit fixture, role identity and the selected child command and exercise one authenticated call across two role fixtures. | X2 |
| B3 | E3 | New oversight fixture advances a clock past the configured interval, alerts per role once, distinguishes failed ticks and clears only on verified successful readback. | X3 |

## Open questions

- Does open PR-only evidence qualify here? Default: a live process is required for this item's measured guarantee, preserving any separately authorized child PR-only mode outside it. Option: explicitly authorize a separate PR-only lifecycle and metric.
- What schedule and alert grace bind by role? Default: interval approved below the shortest role lease with a missed interval alert. Option: a role-specific cadence with the same freshness guard.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.

## Documentation coverage

Create one canonical fragment per numbered rule. Each fragment path in the tree is the lowercase SHA-256 of its source path followed by .map. Write the corresponding rule with one trailing newline.

1. `deploy/systemd/plangraph-claim-heartbeat@.service -> deploy/systemd/README.md`
2. `deploy/systemd/plangraph-claim-heartbeat@.timer -> deploy/systemd/README.md`
