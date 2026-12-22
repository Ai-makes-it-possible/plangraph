# HOST-REJOIN-ONBOARDING

Outcome. A worker host that was unreachable for more than ten minutes gets no new work until its coordinator has brought it up to date and verified it.

- plan_source. Keeper item plangraph:HOST-REJOIN-ONBOARDING as supplied with the brief SHA-256 cfc69a5e1a50cf3ae0a4a891bd58dc61b9e2c857c06a9289c9a339b80ced1663
- base commit. 0ca8eba8792833cd10c9e0c79e52055b7165297e
- card SHA-256. de614b73bd966ac87246da331fb59814176686d1c34784c8b3f987d8901c652e
- tree SHA-256. d1087a4da5c99c2a28e922a79f5c62d1343dcd797498e04b53a0a0b776a9829c
- evidence_after_deploy. One held worker and the success record of the same outage episode, read back before new placement, through each enrolled transport. Needs the owner's GO.

## Dispatch prerequisites

- Item plangraph:AUTOOS-OUT-S6-INSTALLER
- Held at dispatch false

## Objective

One command on the coordinator, `pg-spawnd rejoin HOST`, is the only way a held host becomes ready. "Is this host current" is answered by `plangraph host-setup`, specified in the spec of item plangraph:AUTOOS-OUT-S6-INSTALLER and built with this item; the gate adds only what the host cannot judge about itself.

## Decision sources

- Rule 7.1 (D-6615, D-6632) requires one verified onboarding gate before placement after a disconnection; D-6616, D-6623, D-6624 and D-6655 are named by the item. Their texts are not in this repository; they are taken as summarized by the item and the earlier spec of this key.
- At the base there is no gate: `rust/worker-core/src/worker_host.rs::State::advance` returns a host to ready on the first good probe unless a maintenance window is open, and `skills/host-setup/references/register.md:252` says there is no extra hold.
- Commit db2034a92 on main built a first gate (`rust/pg-spawnd/src/worker_rejoin.rs`); commit 222077a3d removed it to narrow that batch. Use it as source for dispatch, transport and step order, not as is: it trusts a successful unit start as sync proof.
- This spec replaces the earlier spec of this key. Changed: the separate `host-sync rejoin-readback` command with its receipts is dropped (the `repos` step reports the same rows synchronously); install, hooks and units are judged by `host-setup check`; state field names are `needs_rejoin` and `outage_episode`, the names `docs/specs/HOST-REJOIN-ONBOARDING-RUNS-LIVE.md` uses. Kept: thresholds, state rules, the run adapter wire contract and the placement hold.
- Earlier design review r1 (Muse) asked for separate release and checkout proofs, one wire contract in both rejoin specs and explicit rules for legacy state. All three still hold.

## State and ownership

- The coordinator's worker store owns the hold. Measure an outage from the first failed probe to the first good probe. More than 600 seconds sets `needs_rejoin`; 600 seconds or less keeps today's recovery. A maintenance window holds admission for its whole length. While `needs_rejoin` is set, a reachable host has phase `rejoining`. Link recovery still sends its alert and keeps the affected run IDs for the gate (`rust/worker-core/src/worker_host_liveness.rs::Store::observe_liveness`).
- `outage_episode` is a checked, increasing number per host, allocated under the observation lock when an outage latches, and again for an outage during a running gate.
- The stored keys `episode` and `rejoin` are legacy data that `worker_host.rs:33-38` ignores. Keep ignoring them; hence the new names. A missing file is ready. A stored record with phase ready and no outage, miss or maintenance stays ready. A stored record that shows an outage, a miss, a maintenance window or a phase that is not ready, and has no episode, gets one under the lock and stays held; keep its earliest outage time and its runs. A record without usable times is held.
- A per-host gate lock stops two gates; probes keep using the short observation lock. The gate takes the episode and run IDs as a snapshot. Before publishing it takes the observation lock again and compares episode, phase, maintenance, reachability and runs. It writes the attempt record before it publishes ready. A failure or a crash leaves the host held.
- Record: `STATE/rejoin/HOST-EPISODE-NOW-OUTCOME.json` with `version`, `episode`, `host`, `at`, `result`, `steps` (each `step`, `status`, `detail`), `flags` and `runs`. The report types live in `rust/worker-core/src/worker_host_rejoin.rs`: `SyncReport`, `InstallReport`, `FloorReport`, `LegReport`, `ReapReport` and `RunFate`, which the follow-up spec keeps.

### Gate steps, in order

| Step | Checks | Changes on the worker | Undo | Test | Owner |
| --- | --- | --- | --- | --- | --- |
| admit | host is monitored, reachable, held and outside maintenance | nothing | none | X3 | starts the command |
| repos | the JSON rows of `plangraph host-setup apply --only repos --yes --json --host ID` | local changes saved to a branch, checkouts fast-forwarded | switch to the saved branch | X2 | none |
| sync | `plangraph-host-sync.service` started and successful, at most 3600 seconds | release and units updated by host-sync | host-sync's own rollback | X2 | none |
| current | `plangraph host-setup check --json` limited with `--only` to repos, toolchains, agent-clis, binaries, python, config, tokens, release, wsl-guard, spawnd, hooks and readiness exits 0 | nothing | none | X2 X3 | fixes what it names |
| runs | exactly one settled row per affected run from the adapter | what the adapter's owner does | the adapter's owner | X4 | none |
| sweep | the approved worktree sweep leaves no eligible stale worktree | stale worktrees removed by the existing sweep | none, pins and predicates of the sweep hold | X3 | approves the sweep's apply mode |
| floors | measured free disk and RAM above the registry and profile floors | nothing | none | X3 | none |
| legs | at least one configured leg probe exits 0; every probe is recorded | nothing | none | X3 | none |

Network, SSH and sign-in steps of `host-setup` are not part of `current`: the route that reached the worker proves itself, readiness and the leg probes cover sign-ins, and a WSL host reached through Windows SSH must be able to pass. A worker whose `plangraph` has no `host-setup`, or whose site sheet is missing, stays held with that reason; the operator runs `deploy/host-setup.sh` or `plangraph host-setup apply --site FILE` there once.

Each leg comes from `HostEntry.env["PG_REJOIN_LEG_PROBES"]`, a JSON object from leg name to a nonempty array of literal arguments, run on the worker with a 180 second limit and no shell. A missing or empty object gives an empty `LegReport` with an unconfigured flag, which does not count as a passed leg.

### Run adapter wire contract

`PG_REJOIN_RUN_RECONCILER` is a JSON array of argument strings from deployment configuration. Element zero is an absolute executable path. Require a nonempty array, a nonempty executable and no NUL. Invoke directly, without a shell. Write one JSON object to stdin: `schema_version` 1, `host` (registry ID), `episode_id` (unsigned 64 bit), `run_ids` (unique strings, the union of coordinator and last remote affected IDs). Read one object from stdout with the same version, host and episode, and `runs`. Each row has `run_id`, `disposition` (`terminal`, `reattached`, `settled_dead` or `unresolved`), `proof_ref` (nonempty durable receipt reference, null when unresolved) and `reason` (nonempty machine reason when unresolved, null otherwise). Require exit 0 and the exact inventory. Extra, duplicate, missing, queued or unresolved rows hold the host. A missing adapter holds a nonempty inventory. A transport or parse error leaves everything unresolved. The gate changes no claim itself.

## Call paths

- E1. `pg-spawnd rejoin HOST`, dispatched in `rust/pg-spawnd/src/cli.rs` beside `worker-liveness` (line 240), over the transport of `rust/pg-spawnd/src/worker_liveness.rs::remote`. It refuses an unmonitored, unreachable, maintenance-held or ready host.
- E2. `pg_worker_core::worker_host::Store`: observation, latch and publication.
- E3. Placement preflight: native automatic choice, explicit and alias names and forwarding check the hold before any command is sent (`rust/pg-spawnd/src/session/placement.rs`, `rust/pg-spawnd/src/session/remote.rs`). The readers in `rust/worker-core/src/package_placement.rs:118`, `rust/worker-core/src/host_launch.rs:87` and `src/plangraph/spawner/overflow.py:386` already refuse the phase `rejoining` and stay unchanged. A forwarded worker accepts only placements the coordinator confirmed.

## Reuse

- `plangraph host-setup` for checkouts, release, hooks, units and readiness. No second currency check.
- The worker store, its lock and alert outbox (`rust/worker-core/src/worker_host.rs`, `worker_host_liveness.rs`).
- `registry_workers`, `active_run_ids` and `remote` of `rust/pg-spawnd/src/worker_liveness.rs`; `rust/worker-core/src/host_command.rs::capture` for bounds.
- `deploy/systemd/plangraph-host-sync.service` and `deploy/systemd/pg-worktree-sweep.service`, unchanged.

## Slices

These follow slices A to E of the installer spec; G needs C (`repos` and `check --json`). F and G are at most 25 files each.

| Slice | Content | Tests |
| --- | --- | --- |
| F | latch, episode, gate record, wire types | X1 |
| G | `pg-spawnd rejoin`, gate steps, placement hold | X2 to X5 |

Write set of F (9): `rust/worker-core/src/{lib.rs,worker_host.rs,worker_host_liveness.rs,worker_host_rejoin.rs,worker_host_rejoin_wire.rs}`, `rust/worker-core/tests/worker_host_liveness.rs`, `docs/host-tools.md`, `docs-map.d/736450d6b2fdee66c091ccf768d4efe951b5c5983bdf61850236aabb5aa36637.map`, `changelog.d/HOST-REJOIN-ONBOARDING.md`.

Write set of G (13): `rust/pg-spawnd/src/{cli.rs,main.rs,worker_rejoin.rs,worker_rejoin_checks.rs,worker_liveness.rs,session/placement.rs,session/remote.rs}`, `rust/pg-spawnd/tests/worker_rejoin.rs`, `capabilities.toml`, `docs/host-tools.md`, `docs-map.d/ba6e5accca1c4ba724bc5c18653512519bd14c1d1c43db6b0f7e80eaafd122c7.map`, `docs-map.d/8f14542a085fb98f16a063864d738d6ca01e09e325b28cfae17365041591d34f.map`, `changelog.d/HOST-REJOIN-ONBOARDING-2.md`.

## Tests

No test reaches a live host: the binary runs over a fake `ssh` and `wsl.exe` that record each command.

- X1. E2, changed. cargo target worker_host_liveness::outage_over_ten_minutes_holds_through_healthy_probe. Asserts B1's observable result. Short, exact and long outages, maintenance, legacy records.
- X2. E1, changed. cargo target worker_rejoin::rejoin_runs_the_steps_in_order_and_records_them. Asserts B2's observable result.
- X3. E1, changed. cargo target worker_rejoin::rejoin_stays_held_on_any_failed_step. Asserts B2's observable result. Missing host-setup, failed sync, failed check, stale worktree, low floor, failed and unconfigured legs.
- X4. E1, changed. cargo target worker_rejoin::rejoin_refuses_unsettled_run_and_lifts_only_matching_hold. Asserts B3's observable result. Absent, duplicated and unresolved rows, a new outage during publication, a retry that succeeds.
- X5. E3, changed. cargo target worker_rejoin::rejoin_blocks_named_automatic_and_forwarded_placement. Asserts B4's observable result.

## Non-goals

Reattaching live runs and collecting finished ones (HOST-REJOIN-ONBOARDING-RUNS-LIVE), the run owner behind the adapter (HOST-REJOIN-RUN-AUTHORITY), starting the gate from a timer, rolling out hosts, moving credentials, and a second liveness monitor.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | An outage over 600 seconds stays held after good probes; 600 seconds or less recovers as today; legacy records follow the stated rules and keep their runs. | X1 |
| B2 | E1 | The steps run in order, each is recorded, and ready is published only when all pass; any failure leaves the host held with the reason. | X2 X3 |
| B3 | E1 | An unsettled or mismatched run inventory holds the host; only the matching episode lifts the hold. | X4 |
| B4 | E3 | A held host receives no command from named, automatic or forwarded placement. | X5 |
| B5 | E1 | A real outage ends in a held host, one successful rejoin record and only then new work. | judged: needs real hosts and a GO for the unit start and the sweep / the record of the episode is ok and the first placement is later than it / the record, the sweep report and the placement readback |

## Open questions

None holds dispatch; each has a default the writer follows.

- Q1. Drop `host-sync rejoin-readback` in favour of the `repos` step? Default: yes, one implementation of "save and fast-forward".
- Q2. The item's live date and hosts have passed. Default: B5 is proven at the next real outage or a declared one, on the hosts the owner names then.
- Q3. Should an unconfigured leg list hold the host? Default: yes, the item requires probed legs.
