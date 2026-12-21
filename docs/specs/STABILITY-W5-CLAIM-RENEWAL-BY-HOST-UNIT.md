# STABILITY-W5-CLAIM-RENEWAL-BY-HOST-UNIT

- plan_source. Supplied item contract in spec batch sb6. November 27 stability plan, LE-ORCHESTRATOR-CLAIMS-LAPSE-WITHOUT-HEARTBEAT, EXEC-PHASE-LEASE and LANE-GUARD-STARTED-CLAIM-PHASE. SHA-256 of the supplied title 4291d4cd985d7fd487aaa0bc97423fdc0f9c1c0c0be3c61345249eb9bdf30f63
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 4d5dbd1dad028442add7ab1ee595e219ef07e290aec2979a02511e1ce63e2139
- tree SHA-256. 0ed812274119c315e2a8aed0d417803f5bbdf2f661d7e5fee2df397fc3f49bc5
- evidence_after_deploy. Over seven covered UTC days record zero lapsed claims backed by live runs and a successful last run within the approved interval for each role unit. Include alert and expiry observations.

## Objective

Renew each current orchestrator claim backed by an exact live run through an independently scheduled host unit.

## Decision sources

Keeper store_verbs.py::heartbeat_batch owns principal/epoch checks. store_reap.py owns expiry. Reuse the single Rust client/roster command delivered by the child specs. A role instance renews eligible claimed items only when the current authenticated principal, Keeper epoch, roster binding and positive exact owner-run liveness match. An ended or unreachable run supplies no positive renewal evidence. A PR-only continuation is governed by the existing child's PR rules and needs an explicit decision before it can count under this live-run item. EXEC-PHASE-LEASE and LANE-GUARD-STARTED-CLAIM-PHASE retain separate checks.

## State and ownership

Host units run outside the orchestrator session and survive session restarts. Each role owns its configured authenticated principal, current roster and evidence. Keeper owns lease mutation; no local service extends expiry. Reread fresh owner, epoch and run evidence per tick, chunk by the existing Keeper bound and report partial or unavailable outcomes individually. Do not revive stale epochs or treat failed transport as success. Freshness alerting keys on role and scheduled interval, persists last successful tick separately from last attempted tick, and deduplicates alerts until recovery.

## Call paths

- E1. Use one installed plangraph claim-heartbeat command after the child's native client lands. Its role instance validates the configured principal, exact live-run identity and per-item epoch before the existing heartbeat-batch call.
- E2. Start the role-scoped native command from the approved host unit using the usual systemd install/config path.
- E3. Expose last scheduled, attempted and successful renewal evidence to the existing oversight freshness path and report lapsed-live joins for the seven-day observation.

## Reuse

Consolidate child write scopes before starting. Existing designs disagree on unit shape and PR-only eligibility. Reuse the selected child client, roster source and Keeper protocol, and extend that same writer. No second heartbeat implementation is needed.

## Tests

- X1. E1, changed. cargo target plangraph::live_children_survive_orchestrator_session_restart. Asserts B1's result. Drive the real Rust heartbeat command before and after session restart with the same exact live child. A dead or unverifiable owner is left to expire; stale epochs cannot renew or complete.
- X2. E2, changed. cargo target plangraph::role_timer_uses_single_heartbeat_command. Asserts B2's result. Read the unit fixture, role identity and the selected child command and exercise one authenticated call across two role fixtures.
- X3. E3, changed. cargo target plangraph_cli::claim_heartbeat_alerts_once_after_missed_interval. Asserts B3's result. Advance a fixture clock past the configured interval; alert per role once, distinguish failed ticks, and clear only on verified successful readback.

## Non-goals

Expanding Keeper lease duration, granting new claim authority and changing EXEC-PHASE-LEASE or reaper rules are outside scope.

Use Rust for behavior and tests. Apply D-7207 and use the D-7358 owner valve only to unblock a merge, limited to at most 10 changed Python lines per PR for deletions and one-line Rust calls.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph claim_heartbeat && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib claim_heartbeat_alerts_once_after_missed_interval`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Drive the real Rust heartbeat command before and after session restart with the same exact live child. A dead or unverifiable owner is left to expire; stale epochs cannot renew or complete. | X1 |
| B2 | E2 | Read the unit fixture, role identity and the selected child command and exercise one authenticated call across two role fixtures. | X2 |
| B3 | E3 | Advance a fixture clock past the configured interval; alert per role once, distinguish failed ticks, and clear only on verified successful readback. | X3 |

## Open questions

- Which existing child spec owns the implementation and role units? Default: land its selected native command first, then extend it with one template per approved role. Option: fold the per-role scheduling into the existing child's unit implementation before dispatch.
- Does open PR-only evidence qualify here? Default: a live process is required for this item's measured guarantee, preserving any separately authorized child PR-only mode outside it. Option: explicitly authorize a separate PR-only lifecycle and metric.
- What schedule and alert grace bind by role? Default: interval approved below the shortest role lease with a missed interval alert. Option: a role-specific cadence with the same freshness guard.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
