# LE-ORCHESTRATOR-CLAIMS-LAPSE-WITHOUT-HEARTBEAT

- plan_source. Keeper item `plangraph:LE-ORCHESTRATOR-CLAIMS-LAPSE-WITHOUT-HEARTBEAT` (batch p9sg digest). D-6575, D-6580, D-7105, rule 3.120 and the D-3001 EXEC-OWNER-HEARTBEAT dependency plan.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. d3e52c47fd9660f67588e4f05a3de12ab4e6eaf1631ffcbac3c72f5fdcc3ce29
- tree SHA-256. 8ac26fc2efbb4cd591c5679a6f2915ddd5c865826faa310876a405e191c2a56d
- evidence_after_deploy. Read back two consecutive managed timer runs, including a renewal and a deliberately inactive fixture claim that expires. Record the principal, key, epoch and keeper disposition.

## Objective

Renew each orchestrator’s held claims automatically while their associated lanes have verified live work.

## Decision sources

D-6575 authorized a 45-minute timer restricted to the orchestrator's own work. Rule 3.120 and D-7105 assign managed deployment to STABILITY-W5-CLAIM-RENEWAL-BY-HOST-UNIT. Deliver the reusable command and manifest entries in this item so W5 can verify and roll out the same unit. EXEC-OWNER-HEARTBEAT, whose D-3001 plan adds independent execution-owner liveness, owns the eventual reaper change. The current lease and ownership gate is `store_verbs.py::_renew_lease`, which checks claimant and epoch.

Take the principal from the configured Keeper profile and authenticated identity. Call `GET /v1/snapshot` once through `store_read.py::snapshot` using the same authenticated profile that will renew. Its `items` rows include `project`, `key`, `state`, `claimed_by`, `epoch` and `lease_until` (`snapshot_filter.py::_full`). Select locally for configured project, `state == claimed`, `claimed_by == whoami.name`, positive integer epoch and lease later than tick start. The unit reads `PLANGRAPH_CLAIM_HEARTBEAT_CONFIG` from its managed environment file. The required TOML `[projects]` table maps each Keeper project slug to its canonical forge `owner/repo`. Join its currently held claimed item and epoch records to canonical item keys and verified lane facts. A live native supervisor, a live registered hand writer, or a forge-confirmed open PR for the keeper-bound lane and repository counts. Bare branch presence, stale run or launch records, terminal PRs and unknown forge reads supply no positive evidence. Use `feeder/lanes.rs::live_lane_runs` for native and hand evidence. For PR evidence, read `GET /v1/show?key=KEY` and get exact branch names from `store_context.py::_work`'s `work_exists.lanes`. Resolve the repository from `[projects]` and use `ci_watch/github.rs::Gh::pages` to list its open PRs once per project. For each matching `head.ref`, re-read `pulls/{number}` through `Gh::value`. Require state open, the configured `base.repo.full_name` and `head.repo.full_name`, the same PR number and exact branch match after removing an optional `refs/heads/` prefix. API errors and closed or foreign PRs supply no proof. An unavailable source leaves unproven items untouched and produces a partial or failed run report.

## State and ownership

One installed user timer per designated orchestrator profile invokes the Rust command every 45 minutes with no overlap. Each invocation re-reads the claims and lane facts through the configured Keeper profile. Keep renewal state in Keeper.

Sort by key and send disjoint chunks of at most 200 `{key, epoch}` pairs via `POST /v1/heartbeat_batch`, as defined in `store_verbs.py::heartbeat_batch`. Record per-item dispositions in a successful response and continue. On whole-chunk HTTP, transport or malformed-response failure, stop the tick with nonzero status, mark that chunk unknown and later chunks unattempted, and retain completed results. Do not retry per item or resend that chunk in the same tick. The next tick takes a fresh snapshot. Never reclaim a lapsed key, alter an epoch, or renew for a replacement principal. A crash leaves only renewals already committed. The next tick re-reads facts and continues, with no scratch lease to recover.

## Call paths

- E1. `plangraph claim-heartbeat --once` performs the join, renewal and structured summary. Include UTC time, principal, key, epoch and outcome, including inactive, unknown, renewed, stale, denied and transport failure. A bounded read or batch failure gives a nonzero exit with the per-item results available.
- E2. Register user service and timer in `deploy/manifest.toml`, on the designated controller through existing host-sync deployment and profile configuration. Reuse the service account and profile environment. Cut over any operator-approved stopgap timer only after readback of the installed unit. Leave the same verb callable by the W5 rollout probe.

## Reuse

Use `api.py`'s existing `heartbeat_batch` route, the Keeper client used by `feeder/adapters.rs`, and the existing scheduler and deployment conventions. Keep the lease clock and authorization in Keeper.

## Tests

- `claim_heartbeat_renews_only_live_lanes_owned_by_the_profile` drives the command with a fake Keeper and lane/forge feeds. Cover native, hand and open PR evidence alongside terminal, unknown and foreign lanes. Assert the submitted key/epoch pairs and per-item results.
- `claim_heartbeat_rechecks_epoch_on_retry_and_reports_partial_failure` drives two timer-equivalent calls against the same fixture. Change owners and epochs between reads, return a per-item refusal and prove unaffected chunks still run, then lose a whole-chunk reply and prove subsequent chunks are unattempted. Assert the 200-key split and fresh retry. Simulate expiry of an inactive claim.

## Non-goals

Keeper schema and reaper changes belong to EXEC-OWNER-HEARTBEAT. W5 owns enabling and verifying the unit on the configured host.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p plangraph-cli --bin plangraph claim_heartbeat
```
