# LE-CLAIM-HEARTBEAT-WITHOUT-WORK

Detect and release idle high-priority claims kept alive by heartbeats

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 8686e7e1c279283babcc93b8ff4dfb2ac91b195b9c85b42c2af950f145171020.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 533acd432853267578a5aba34bec99bf0a98d43fe612f19584bfec860adf2cbf
- tree SHA-256. 88060f2ac61b728b9f5b22971ac1e7c6b117cff326fb1bdcf2f69eec60ae3b91
- spec format. typed-facts
- evidence_after_deploy. The workstation/controller oversight digest reports current idle claims and hours idle with matching Keeper claim epoch, alert and release incident.

## Objective

Alert once after two hours without work and release an unheld p9 or p10 idle claim after six hours.

## Decision sources

The supplied contract distinguishes claim activity from lease renewals. `src/plangraph/keeper/store_verbs.py::_heartbeat_batch` renews claims, `src/plangraph/keeper/store_context.py::_last_activity` reads the newest event, and `src/plangraph/keeper/store_reap.py::_reap` expires leases. Compute the work watermark from qualifying events tied to the current claimant and epoch or verified trailer commits on registered lanes. Use existing routing authority for dated holds. Reconcile ownership with `docs/specs/ORCH-CLAIM-HEARTBEAT-LIVE-ROSTER.md`. Retain its roster/renewal scope.

## State and ownership

Use the current claim epoch as the idempotency boundary. Base idle age on the latest verified work at or after claim start, or claim start if no work arrived. Events carrying commits, evidence, incidents, delegated runs or real status progress qualify. Heartbeats, watchdog reports and its own incident do not. Missing Git/lane evidence marks the observation incomplete and defers releases. At release, recheck epoch, claimant, priority, hold deadline and activity watermark in the existing Keeper transaction. Emit one alert addressed to holder and routing, and one release incident per qualifying epoch. Work or a new epoch resolves the old alert. A crash before commit leaves no release.

Generate one canonical docs-map fragment per source for `rust/plangraph-cli/tests/keeper_claim_idle.rs`. Each maps to `docs/keeper-operations.md`. The card glob authorizes the generated map filenames.

## Call paths

E1. Install the Rust idle-claim projection at the existing native keeper daemon ready boundary and use the active reaper's lifecycle. Collect lane and work facts outside the global lock. Serialize the final comparison and transition with the regular lease/reaper path. E2. Include readback in the heartbeat-batch response and oversight digest in `rust/plangraph-cli/src/oversight/checks/keeper.rs`, preserving ordinary renewal fields.

- E1. Keeper reaper and live claim activity.
- E2. Heartbeat and oversight readback.

## Reuse

Use the established FFI callback pattern in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs` and existing Keeper alert, incident, lease and cleared execution records. If keeper event-fold work is landed first use its Rust mutation boundary and revise the scoped attachment. Dispatch after LE-IN-KEEPER-MERGE-REFRESH-HOLDS-THE-LOCK-AND-GROWS-THE-HEAP lands. Rebase onto that change and extend its callback registration in python/daemon.rs and python.rs. Keep claim callbacks separate from merge-close timing and verify the previous slice's lock checks.

## Tests

- X1. E1, changed. cargo target keeper_claim_idle::idle_claim_alerts_once_then_releases_with_incident. Asserts B1's result. File `rust/plangraph-cli/tests/keeper_claim_idle.rs` (new). Test new. Drive a real fixture reaper at 3 h and 6 h with successful renewals, assert one alert and one p10 release, and verify dated hold, p8 and changed epoch are protected.
- X2. E1, changed. cargo target keeper_claim_idle::verified_trailer_commit_resets_idle_window. Asserts B1's result. File `rust/plangraph-cli/tests/keeper_claim_idle.rs` (new). Test new. Verify a trailer commit on another registered lane resets the current epoch's age, while stale events and heartbeat-only activity do not. Simulate unavailable Git facts and require no release.
- X3. E2, changed. cargo target plangraph_cli::oversight::checks::keeper_tests::keeper_digest_reports_idle_age_and_epoch. Asserts B2's result. File `rust/plangraph-cli/src/oversight/checks/keeper_tests.rs` (changed). Test new. Project the fixture heartbeat summary in the digest with exact idle age and epoch; distinguish no idle rows from unavailable observation.

## Non-goals

Ordinary expiry, priority inheritance and the holder renewal policy retain their current ownership.

## Acceptance

Run the named Rust test targets and retain the live digest with idle hours, alert recipient and release incident if applicable.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Lease renewals alone yield one alert and, for an eligible claim, one incident and release. Verified work prevents it. | X1 X2 |
| B2 | E2 | The digest reflects current epoch and hours idle. It names unavailable evidence. | X3 |

## Questions

- Which typed status or incident events qualify as work and which dated hold is canonical? Option A (default) would use current-epoch events linked to verifiable progress and an existing authorized, expiring routing hold. Option B would require an explicit work receipt and hold schema migration with separate keeper approval.
- How should the frozen heartbeat-batch CLI surface its new report field? Option A (default) would confirm its existing format already prints extension fields, then wire only the Rust callback. Option B would approve a Rust heartbeat-batch entry point, including its dispatcher and callers, before activating that part.

## Activation

Wait for the merge-lock slice to land before assigning this card. Use the landed callback registration for the claim and renewal paths. An overlapping callback change requires a refreshed card before dispatch.
