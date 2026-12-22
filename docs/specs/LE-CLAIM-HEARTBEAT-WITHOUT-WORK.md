# LE-CLAIM-HEARTBEAT-WITHOUT-WORK

- plan_source. Supplied keeper digest for `plangraph:LE-CLAIM-HEARTBEAT-WITHOUT-WORK`.
- base commit. `38e38aaee`.
- card SHA-256. 04df112123e2986153786f5e7001ec2dcbc50ade92556b6a7e5b8db9be18fe02
- tree SHA-256. dced1180c7abb0ec477ea5bc478a159f677639a595cf77ab0e032126263a91c4
- evidence_after_deploy. Read the scheduled watchdog digest on the controller and record the item, claim epoch, idle hours, alert delivery, and any resulting release incident.

## Objective

Detect live leases with no claim work after two hours and release eligible high-priority claims after six.

## Decision sources

The Keeper claim row is authoritative for state, holder, epoch, priority and lease expiry (`src/plangraph/keeper/store_read.py:205`). Read current rows from the authenticated snapshot and reread full items via show or the store inside mutation. Determine successful renewal separately from Keeper's audit records (`src/plangraph/keeper/store_verbs.py:289`, `src/plangraph/keeper/store_verbs.py:391`), matching key and current claim interval. Extend the native heartbeat path to record an explicit epoch-bound renewal observation for subsequent batches and single renewals. The item event feed supplies qualifying work only. Start the idle clock at claim acquisition or the latest qualifying work, whichever is later. Count attributable evidence, incidents, delegate runs and recorded status observations. For commits, use the pinned project repository and lane refs, matching whole Plan-Item trailers and recording the first verified observation within this epoch. A commit discovered through any registered lane qualifies. An unreadable or incomplete scan leaves the release ineligible.

An expiring routing hold names the item, epoch and UTC expiry through a protected decision row. Recheck it at the release boundary. The existing critical-path watchdog (`src/plangraph/keeper/crit_path_stall.py::_scan`) retains its dependency scope and 12/24-hour escalation. The live-lease policy covers renewed claims at 2/6 hours. One scheduled service runs both modes, with separate kinds and state. The live-lease alert never substitutes for a critical-path escalation.

## State and ownership

The installed Keeper owns all claim writes. Serialize the epoch-bound renewal observation with the lease write. For an idle release, recheck holder, current live expiry, successful renewal in this epoch, latest work observation, priority 9/10 and any hold in the same transaction as release. Pin and recheck the observed project refs before applying a release and refuse when completeness cannot be established. Use the existing release primitive and publish one incident with it in the same transaction. Persist alert delivery with a stable item/epoch/last-work identity. A released or newly active claim ends the old alert episode.

## Call paths

E1. Use the existing critical-path timer and service. Its new Rust watchdog command invokes the existing critical-path mode and evaluates renewed claims from the native authenticated Keeper command. Surface its digest and deliver once to routing and the holder.

B1/X1. Bind Rust callbacks from the installed Keeper daemon ready hook (`rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::ready`). Port the lease-batch projection at the store boundary and the scoped idle-release transaction into the listed claim-activity module. Preserve the existing principal checks, idempotency replay, refusal codes and per-key response ordering. Use the existing daemon control transport for a narrowly typed controller release action, authorized for its configured routing principal. Ordinary CLI/API release keeps its existing contract. Emit `idle_hours` and renewed idle rows in the heartbeat response. Expose them through the native `plangraph keeper --as ROLE heartbeat-batch` renderer and the existing JSON heartbeat output for legacy callers. The frozen direct CLI's text renderer (`src/plangraph/keeper/fmt.py:388`) has a fixed row format. Invoking it directly in text mode still shows only its existing columns.

## Reuse

Use the existing snapshot/show route and Keeper transaction and event primitives (`src/plangraph/keeper/store_verbs.py::_release_claim`). Reuse `rust/plangraph-cli/src/keeper_policy/deploy_snapshot/objects.rs::trailer_values` within the policy module and the registered project/ref machinery. Use the existing fleet-bus adapter and preserve the critical-path reader’s state and redelivery contract.

## Tests

- E1 · new · `rust/plangraph-cli/tests/keeper_claim_activity.rs` · `idle_claim_digest_uses_current_claim_and_verified_work`. Drive the scheduled command at three hours. Verify one idle alert, a separate critical-path escalation, suppression after a tagged commit on another lane, and no alert from a renewal in a prior epoch.
- B1 · new · `rust/plangraph-cli/tests/keeper_claim_activity.rs` · `idle_release_is_atomic_and_fenced_by_current_claim`. Use the installed daemon API to release one six-hour priority-10 claim with an incident, and cover priority 8, a hold, and work or epoch changes between scan and write.
- X1 · new · `rust/plangraph-cli/tests/keeper_claim_activity.rs` · `heartbeat_batch_reports_renewed_idle_claims_through_normal_verb`. Drive the HTTP verb and native text client. Assert existing results and exit codes, idle hours for successful current renewals, and no idle annotation on refusals or incomplete observations.

## Non-goals

Preserve the ordinary watchdog lease-lapse rule, priority scale, and holder authorization. Keep existing historical activity views compatible.

## Acceptance

Run the card check. The test fixture starts the real native Keeper daemon and uses the same transport and callbacks as the deployed service. Read back the normal critical-path escalation and renewed-claim digest separately. Coordinate shared daemon bindings with the decision-close and deploy-hold work packets.

Update mapped reference docs and the capability entry, and add the item changelog fragment. Map new source in `docs-map.d/<fragment>.map`.
