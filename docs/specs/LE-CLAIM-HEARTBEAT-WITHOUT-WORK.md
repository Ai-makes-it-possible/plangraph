# LE-CLAIM-HEARTBEAT-WITHOUT-WORK

- plan_source. Supplied keeper digest for `plangraph:LE-CLAIM-HEARTBEAT-WITHOUT-WORK`.
- base commit. `38e38aaee`.
- card SHA-256. 94dee6719df423df8f024a26bc17148ee82827e5d9fb682618d7b37d58e0c4ed
- tree SHA-256. 48aeea9d35c15177e706d20319e710978fd6c616c27e5bccc13bb3e33f151b99
- evidence_after_deploy. Read the scheduled watchdog digest on the controller and record the item, claim epoch, idle hours, alert delivery, and any resulting release incident.

## Objective

Detect live leases with no claim work after two hours and release eligible high-priority claims after six.

## Decision sources

The incident demonstrates that liveness and work diverge. `src/plangraph/keeper/store_verbs.py::_heartbeat_batch` renews claims and `src/plangraph/keeper/store_context.py::_last_activity_map` supplies the existing activity view. Use the claim timestamp as the floor and qualifying work in the same item and epoch as the clock source. Count exact Plan-Item trailer commits across relevant lane refs using observed timestamps, evidence, incidents, delegate runs and attributable status lines. Use lease renewals only as proof that the still-live claim is in scope. Require a routing-recorded dated hold bound to the claim and evaluated against its current expiry.

### Open questions

- Q1. Which surface owns the transactional release and heartbeat response? Default: wait for the Rust Keeper mutation port and bind both at the existing endpoints. Alternative: authorize a separate compatibility cutover first. The files in this card cover the Rust policy and watchdog integration; the driver must add the selected mutation port’s verified write paths before dispatch.
- Q2. What form carries the dated routing hold? Default: an expiring typed Keeper hold bound to key and epoch. Alternative: a protected decision row with exact key, epoch and UTC expiry.

The defaults below the choices are proposals for the driver. Confirm them before dispatch and update affected paths if the selected option changes the interface.

## State and ownership

Keeper owns the claim and persists alert and release receipts. Compare the epoch, holder, live lease, latest qualifying work, p9/p10 threshold and hold again at the mutation boundary. A successful forced release and its incident publish together. Deduplicate alert delivery per idle episode and use a stable delivery ID on retry. A new work event starts a new episode. Incomplete commit or event observations leave the claim unknown and prevent release. Keep normal lease-lapse handling active.

## Call paths

E1. Watchdog reads the authenticated event feed and reports idle hours to routing and the holder. B1. Scheduled apply uses the same policy after a fresh claim read. X1. Batch heartbeat lists the renewed idle claims from the shared policy; preserve per-key renewals and individual error results. The base Keeper routes are Python-owned, so the Rust port in Q1 is a dispatch dependency. A client-side watchdog must leave the authoritative mutation to Keeper.

## Reuse

Use `rust/plangraph-cli/src/keeper_events.rs::Client::events` from the CLI crate, the existing Keeper watchdog check in `rust/plangraph-cli/src/oversight/checks/keeper.rs::evaluate`, and one Rust policy entry for both producers. Use the existing claim release and incident authority once ported.

## Tests

- E1 · changed · `rust/plangraph-cli/tests/oversight_operational.rs` · `idle_claim_digest_alerts_once_and_work_resets_clock`. Drive the scheduled digest at three hours with repeated renewals, a duplicate tick and a separate claim with an exact trailer on a different lane.
- B1 · new · `rust/plangraph-cli/tests/keeper_claim_activity.rs` · `idle_claim_release_requires_six_hours_priority_and_fresh_epoch`. Drive the policy and eventual release boundary with six-hour p10, p8, an active/expired hold and a concurrent work or epoch update. Verify the released epoch and single incident.
- X1 · new · `rust/plangraph-cli/tests/keeper_claim_activity.rs` · `heartbeat_batch_lists_only_the_renewed_idle_claims`. Drive the existing batch response through the port fixture and assert renewed idle rows alongside active and refused controls.

## Non-goals

Preserve the ordinary watchdog lease-lapse rule, priority scale, and holder authorization. Keep existing historical activity views compatible.

## Acceptance

Run the card’s `check_cmd` and require each named case to run and pass. Record the live evidence listed above.

Update the mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
