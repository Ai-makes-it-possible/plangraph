# LE-ORCHESTRATOR-CLAIMS-LAPSE-WITHOUT-HEARTBEAT

- plan_source. Keeper item `plangraph:LE-ORCHESTRATOR-CLAIMS-LAPSE-WITHOUT-HEARTBEAT` (batch p9sg digest). D-6575, D-6580, D-7105, rule 3.120 and the D-3001 EXEC-OWNER-HEARTBEAT dependency plan.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. e25e74ff2d06edba74aebaca3ef22c6f8f7f38fcf678e869e7eab559ac5e79a4
- tree SHA-256. 1e3e4a74d0f80267e717fbaadcf4ce4a4b02ac3f2b69e383ea4f1050953af1c7
- evidence_after_deploy. Read back two consecutive managed timer runs, including a renewal and a deliberately inactive fixture claim that expires. Record the principal, key, epoch and keeper disposition.

## Objective

Renew each orchestrator’s held claims automatically while their associated lanes have verified live work.

## Decision sources

D-6575 authorized a 45-minute timer restricted to the orchestrator's own work. Rule 3.120 and D-7105 assign managed deployment to STABILITY-W5-CLAIM-RENEWAL-BY-HOST-UNIT. Deliver the reusable command and manifest entries in this item so W5 can verify and roll out the same unit. EXEC-OWNER-HEARTBEAT, whose D-3001 plan adds independent execution-owner liveness, owns the eventual reaper change. The current lease and ownership gate is `store_verbs.py::_renew_lease`, which checks claimant and epoch.

Take the principal from the configured Keeper profile and authenticated identity. Verify each returned claim state and epoch with the same profile that will renew it. Use the existing item-list or context read for the configured projects, with the same fencing fields as the existing heartbeat API. Join its currently held claimed item and epoch records to canonical item keys and verified lane facts. A live native supervisor, a live registered hand writer, or a forge-confirmed open PR for the keeper-bound lane and repository counts. Bare branch presence, stale run or launch records, terminal PRs and unknown forge reads supply no positive evidence. Reuse the feeder lane facts in `feeder/lanes.rs` and its registered writer identity instead of counting process names or titles. An unavailable source leaves unproven items untouched and produces a partial or failed run report.

## State and ownership

One installed user timer per designated orchestrator profile invokes the Rust command every 45 minutes with no overlap. Each invocation re-reads the claims and lane facts using existing credentials. Keep renewal state in Keeper. Use `heartbeat_batch` with the limit enforced in store_verbs.py::_validate_lease_batch and key/epoch pairs. Preserve each returned disposition and continue through unrelated refusals. Never reclaim a lapsed key, alter an epoch, or renew for a replacement principal. A crash leaves only renewals already committed. The next tick re-reads facts and continues, with no scratch lease to recover.

## Call paths

- E1. `plangraph claim-heartbeat --once` performs the join, renewal and structured summary. Include UTC time, principal, key, epoch and outcome, including inactive, unknown, renewed, stale, denied and transport failure. A bounded read or batch failure gives a nonzero exit with the per-item results available.
- E2. Register user service and timer in `deploy/manifest.toml`, on the designated controller through existing host-sync deployment and profile configuration. Reuse the service account and profile environment. Cut over any operator-approved stopgap timer only after readback of the installed unit. Leave the same verb callable by the W5 rollout probe.

## Reuse

Use `api.py`'s existing `heartbeat_batch` route, the Keeper client used by `feeder/adapters.rs`, and the existing scheduler and deployment conventions. Keep the lease clock and authorization in Keeper.

## Tests

- `claim_heartbeat_renews_only_live_lanes_owned_by_the_profile` drives the command with a fake Keeper and lane/forge feeds. Cover native, hand and open PR evidence alongside terminal, unknown and foreign lanes. Assert the submitted key/epoch pairs and per-item results.
- `claim_heartbeat_rechecks_epoch_on_retry_and_reports_partial_failure` drives two timer-equivalent calls against the same fixture. Change owners and epochs between reads, deny one batch and prove unaffected batches still run. Simulate expiry of an inactive claim.

## Non-goals

Keeper schema and reaper changes belong to EXEC-OWNER-HEARTBEAT. W5 owns enabling and verifying the unit on the configured host.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p plangraph-cli --bin plangraph claim_heartbeat
```
