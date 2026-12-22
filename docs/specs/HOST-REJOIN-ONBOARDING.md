# HOST-REJOIN-ONBOARDING

Outcome. A worker host that was unreachable for more than ten minutes gets no new work until its coordinator has brought it up to date and verified it.

- plan_source. Keeper item plangraph:HOST-REJOIN-ONBOARDING as supplied with the brief SHA-256 cfc69a5e1a50cf3ae0a4a891bd58dc61b9e2c857c06a9289c9a339b80ced1663
- base commit. 0ca8eba8792833cd10c9e0c79e52055b7165297e
- card SHA-256. 33387661834c6476d1fdfa95b94f1acf2e8a1e4ee510144d2f5b7c6e87845b45
- tree SHA-256. b854d08dfafab6e39be81b3a05862de8f7aff11b03a3ef98cdf6c1983347a430
- evidence_after_deploy. One held worker and the success record of the same outage episode, read back before new placement, through each enrolled transport. Needs the owner's GO.

## Dispatch prerequisites

- Held at dispatch false

## Objective

One command on the coordinator, `pg-spawnd rejoin HOST`, is the only way a held host becomes ready. "Is this host current" is answered by `plangraph host-setup`, specified in the spec of item plangraph:AUTOOS-OUT-S6-INSTALLER and built with this item; the gate adds only what the host cannot judge about itself.

## Decision sources

- Rule 7.1 (D-6615, D-6632) requires one verified onboarding gate before placement after a disconnection; D-6616, D-6623, D-6624 and D-6655 are named by the item. Their texts are not in this repository; they are taken as summarized by the item and the earlier spec of this key.
- At the base there is no gate: `rust/worker-core/src/worker_host.rs::State::advance` returns a host to ready on the first good probe unless a maintenance window is open, and `skills/host-setup/references/register.md:252` says there is no extra hold.
- Commit db2034a92 on main built a first gate (`rust/pg-spawnd/src/worker_rejoin.rs`); commit 222077a3d removed it to narrow that batch. Use it as source for dispatch, transport and step order, not as is: it trusts a successful unit start as sync proof.
- This spec replaces the earlier spec of this key. Changed: the separate `host-sync rejoin-readback` command with its receipts is dropped (the `repos` step reports the same rows synchronously); install, hooks and units are judged by `host-setup check`; state field names are `needs_rejoin` and `outage_episode`, the names `docs/specs/HOST-REJOIN-ONBOARDING-RUNS-LIVE.md` uses. Kept: thresholds, the run adapter wire contract and the placement hold.
- Earlier design review r1 (Muse) asked for separate release and checkout proofs, one wire contract in both rejoin specs and explicit rules for legacy state. All three still hold.

## Decisions

- The `repos` step of `host-setup` is the only "save and fast-forward"; there is no `host-sync rejoin-readback`.
- The live proof happens at the next real or declared outage, on the hosts the owner names then.
- A host with no configured leg probe stays held.
- Slice G only records an outage and reports it. Slice H switches the hold on, in the change that adds the command that clears it, so no landing order leaves a host held without a way out.
- The gate runs no worktree sweep. `pg-worktree-sweep.service` starts with a pass that removes hand-writer clones when `PLANGRAPH_HAND_WRITER_APPLY=1` (`deploy/systemd/pg-worktree-sweep.service:12`), the report-only call needs paths that only the unit's env files hold, and the gate would read nothing from it. The worker's own timer keeps running; the sweep step and its receipt stay with HOST-REJOIN-ONBOARDING-RUNS-LIVE. The `floors` step protects the disk.

## State and ownership

- The coordinator's worker store owns the latch. Measure an outage from the first failed probe to the first good probe. More than 600 seconds sets `needs_rejoin`; 600 seconds or less recovers as today. A maintenance window holds admission for its whole length, and the duration rule is applied at the first good probe also inside it.
- The new fields are stored inside the record's `link` object. `State` refuses unknown fields and `Link` does not (`rust/worker-core/src/worker_host.rs:28`, `rust/worker-core/src/worker_host_liveness.rs:17`), so a rolled-back build still reads the record and behaves as today.
- `outage_episode` is a checked, increasing number per host, allocated under the observation lock when a latch is first saved, and again for an outage during a running gate.
- While `needs_rejoin` is set, liveness never clears `link.unknown_runs`; only publication does, after each run has a settled row.
- Slice G leaves placement as it is today. A good probe of a latched record whose `link.reported_episode` differs from `outage_episode` queues the recovery alert, also when no outage was announced, and sets it. `down_since` is the outage start or, when the record no longer has one, its `observed_at`. The Keeper accepts only its fixed `worker_host` fields (`src/plangraph/keeper/store_messages.py:24`), so the queued event carries `needs_rejoin` and `outage_episode` and the bridge puts them in the alert's summary text alone: "outage latched, episode N".
- From slice H a latched host that answers has phase `rejoining`, a latch recorded under G included, from H's first observation; `rejoin` is its way out. A monitored entry with `os` windows and no `wsl_distro` cannot run `host-setup`: its store is opened ungated (`Store::ungated`), which records the latch and never holds.
- The stored keys `episode` and `rejoin` are legacy data that `worker_host.rs:33-38` ignores. Keep ignoring them; hence the new names.
- Missing and legacy records. A missing file is ready. `phase`, `missed` and `observed_at` are required fields (`rust/worker-core/src/worker_host.rs:29`): a record without them does not parse, is refused as "worker host state unavailable" as today and is not migrated. A legacy record is one whose `link` lacks `needs_rejoin`; the first write by the new code adds it, `set_maintenance` included. A legacy record with any ID in `link.unknown_runs` latches and keeps those runs, whatever its phase and outage start: a good probe inside a maintenance window has already erased the outage start while the runs remain. A legacy record in phase `unreachable` without `outage_since` also latches, its duration being unknown. Any other legacy record with `outage_since` is measured by the 600 second rule at its first good probe; the rest behave as today.
- A per-host gate lock stops two gates; probes keep using the short observation lock. The gate takes the episode and run IDs as a snapshot. Before publishing it takes the observation lock again and compares the latch, episode, maintenance, reachability and runs. It writes the attempt record before it publishes ready. A failure or a crash leaves the host latched.
- Record: `STATE/rejoin/HOST-EPISODE-NOW-OUTCOME.json` with `version`, `episode`, `host`, `at`, `result`, `steps` (each `step`, `status`, `detail`), `flags` and `runs`. The report types live in `rust/worker-core/src/worker_host_rejoin.rs`: `SyncReport`, `InstallReport`, `FloorReport`, `LegReport`, `ReapReport` and `RunFate`, which the follow-up spec keeps; `publish_ready` there does the compare, record and publish.

### Gate steps, in order

| Step | Checks | Changes on the worker | Undo | Test | Owner |
| --- | --- | --- | --- | --- | --- |
| admit | host is monitored, gated, reachable, latched and outside maintenance | nothing | none | X3 | starts the command |
| repos | `plangraph host-setup apply --only repos,python --host ID --yes --json` exits 0 with the checkout rows checked as below | local changes saved to a ref, checkouts moved to the default tip, the Python environment brought to the checkout's requirements | switch to the saved ref | X2 X3 | none |
| sync | `plangraph-host-sync.service` started and successful, at most 3600 seconds | release and units updated by host-sync | host-sync's own rollback | X2 | none |
| current | `plangraph host-setup check --host ID --json --only repos,workdisk,toolchains,agent-clis,binaries,python,config,tokens,release,wsl-guard,spawnd,hooks,readiness` exits 0 | nothing | none | X2 X3 | fixes what it names |
| runs | exactly one settled row per affected run from the adapter | what the adapter's owner does | the adapter's owner | X4 | none |
| floors | measured free disk and RAM above the registry and profile floors | nothing | none | X3 | none |
| legs | at least one configured leg probe exits 0 and none fails | nothing | none | X3 | none |

The `sync` start proves nothing by itself; `current` proves it, through the release readback and the checkout rows. While the tip of `main` has no green release, `current` fails, the host stays held and a later run passes. The gate reads the worker's UID with `id -u` and starts the unit as `env XDG_RUNTIME_DIR=/run/user/UID systemctl --user start plangraph-host-sync.service`, because a `wsl.exe --exec` command has no login session.

Checking the `repos` rows. The coordinator requires one row for each key of `repos` in its own registry entry for HOST (`rust/worker-core/src/hosts.rs::HostEntry`), no more and no fewer; in each row `fetched_tip` is a full object ID equal to `head`; a row with `local_changes` true names a nonempty `saved_ref` and a full `saved_head`, which the worker verified before writing the row. A missing or extra key, for example because the worker's own `hosts.json` is behind, holds the host.

`check` does not evaluate step needs, so the list above passes without the network, SSH and sign-in steps: the route that reached the worker proves itself, readiness and the leg probes cover sign-ins, and a WSL host reached through Windows SSH must be able to pass. It needs no login profile: `host-setup` loads the user's `plangraph.env` itself. All of these commands run as the fleet user without root. A worker whose `plangraph` has no `host-setup`, or whose saved values are missing, stays held with that reason; the operator runs the shell file there once from the operator's own copy, `sudo sh host-setup.sh --repo URL --host ID --user NAME --site FILE --work-root PATH --vendor-installers --yes`, with the work root the host already uses.

Each leg comes from `HostEntry.env["PG_REJOIN_LEG_PROBES"]`, a JSON object from leg name to a nonempty array of literal arguments, run on the worker with a 180 second limit and no shell. A missing or empty object gives an empty `LegReport` with an unconfigured flag, which does not count as a passed leg.

### Run adapter wire contract

`PG_REJOIN_RUN_RECONCILER` is a JSON array of argument strings from deployment configuration. Element zero is an absolute executable path. Require a nonempty array, a nonempty executable and no NUL. Invoke directly, without a shell. Write one JSON object to stdin: `schema_version` 1, `host` (registry ID), `episode_id` (unsigned 64 bit), `run_ids` (unique strings, the union of coordinator and last remote affected IDs). Read one object from stdout with the same version, host and episode, and `runs`. Each row has `run_id`, `disposition` (`terminal`, `reattached`, `settled_dead` or `unresolved`), `proof_ref` (nonempty durable receipt reference, null when unresolved) and `reason` (nonempty machine reason when unresolved, null otherwise). Require exit 0 and the exact inventory. Extra, duplicate, missing, queued or unresolved rows hold the host. A missing adapter holds a nonempty inventory. A transport or parse error leaves everything unresolved. The gate changes no claim itself. The two message types are `ReconcileRequest` and `ReconcileResponse` in `rust/worker-core/src/worker_host_rejoin_wire.rs`.

## Call paths

- E1. `pg-spawnd rejoin HOST`, dispatched in `rust/pg-spawnd/src/cli.rs` beside `worker-liveness` (line 240), over the transport of `rust/pg-spawnd/src/worker_liveness.rs::remote`. It refuses an unmonitored, ungated, unreachable, maintenance-held or unlatched host.
- E2. `pg_worker_core::worker_host::Store`: observation, latch and publication, and the alert through `rust/plangraph-cli/src/host_link_bridge.rs`.
- E3. Placement preflight on the coordinator: native automatic choice, explicit and alias names and forwarding check the hold before any command is sent (`rust/pg-spawnd/src/session/placement.rs`, `rust/pg-spawnd/src/session/remote.rs`). The readers in `rust/worker-core/src/package_placement.rs:118`, `rust/worker-core/src/host_launch.rs:87` and `src/plangraph/spawner/overflow.py:386` already refuse the phase `rejoining` and stay unchanged.

## Reuse

- `plangraph host-setup` for checkouts, release, hooks, units and readiness. No second currency check.
- The worker store, its lock and alert outbox (`rust/worker-core/src/worker_host.rs`, `worker_host_liveness.rs`).
- `registry_workers`, `active_run_ids` and `remote` of `rust/pg-spawnd/src/worker_liveness.rs`; `rust/worker-core/src/host_command.rs::capture` for bounds.
- `deploy/systemd/plangraph-host-sync.service`, unchanged.

## Slices

Two slices, each one writer session and one review of at most 25 files. The card and tree of this spec authorize slice G only. Slice H starts after G merged and after installer slices C and D merged (`repos`, `python` and the whole `check --json`); its card declares item plangraph:AUTOOS-OUT-S6-INSTALLER as a prerequisite. Before H is dispatched, its row and write set below become the card and tree of that dispatch.

| Slice | Content | Tests it creates | Check | Window and estimate |
| --- | --- | --- | --- | --- |
| G | latch, episode, legacy records, report, gate record and publication, wire types; placement unchanged | X1, X6, X8 | `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test worker_host_liveness` and `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib host_link_bridge` | 256k, 95000 |
| H | the hold, `pg-spawnd rejoin`, gate steps, placement refusal, guide text | X2 to X5, X7 | `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test worker_host_liveness` and `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test worker_rejoin` | 256k, 140000 |

The full check, run after H: all three commands.

Write set of G (10): `rust/worker-core/src/{lib.rs,worker_host.rs,worker_host_liveness.rs,worker_host_rejoin.rs,worker_host_rejoin_wire.rs}`, `rust/worker-core/tests/worker_host_liveness.rs`, `rust/plangraph-cli/src/host_link_bridge.rs`, `docs/host-rejoin-state.md`, `docs-map.d/736450d6b2fdee66c091ccf768d4efe951b5c5983bdf61850236aabb5aa36637.map`, `changelog.d/HOST-REJOIN-ONBOARDING-STATE.md`.

Write set of H (17): `rust/pg-spawnd/src/{cli.rs,main.rs,worker_rejoin.rs,worker_rejoin_checks.rs,worker_liveness.rs,session/placement.rs,session/remote.rs}`, `rust/pg-spawnd/tests/worker_rejoin.rs`, `rust/worker-core/src/worker_host.rs`, `rust/worker-core/tests/worker_host_liveness.rs`, `capabilities.toml`, `docs/host-tools.md`, `skills/host-setup/references/register.md` (the R7 bullet at lines 249 to 252, which says there is no extra hold), `docs/host-classes.md` (mapped to the skill), `docs-map.d/ba6e5accca1c4ba724bc5c18653512519bd14c1d1c43db6b0f7e80eaafd122c7.map`, `docs-map.d/8f14542a085fb98f16a063864d738d6ca01e09e325b28cfae17365041591d34f.map`, `changelog.d/HOST-REJOIN-ONBOARDING-GATE.md`.

H edits `worker_host.rs` and its test again, after G merged, and rewrites the expectation of `long_outage_recovers_without_an_onboarding_command`, which states the behaviour H replaces. `capabilities.toml`, `register.md` and `docs/host-classes.md` are also written by installer slices; those merged before H starts.

## Tests

No test reaches a live host: the binary runs over a fake `ssh` and `wsl.exe` that record each command.

- X1. E2, changed. cargo target worker_host_liveness::outage_over_ten_minutes_latches_and_keeps_its_runs. Asserts B1's observable result. Short, exact and long outages, maintenance, legacy records of every kind above, runs kept over later good probes, phase as today.
- X6. E2, changed. cargo target worker_host_liveness::ready_is_published_only_for_the_matching_episode. Asserts B6's observable result. A new outage, a maintenance window and a changed run set between snapshot and publication; record before ready.
- X8. E2, changed. cargo target host_link_bridge::tests::latched_host_is_named_in_the_summary_only. Asserts B8's observable result.
- X7. E2, changed. cargo target worker_host_liveness::latched_host_stays_rejoining_until_published. Asserts B7's observable result. A latch written without the hold, good probes, publication, and an ungated store.
- X2. E1, changed. cargo target worker_rejoin::rejoin_runs_the_steps_in_order_and_records_them. Asserts B2's observable result. Every `host-setup` command line carries `--host`.
- X3. E1, changed. cargo target worker_rejoin::rejoin_stays_held_on_any_failed_step. Asserts B2's observable result. Missing host-setup, a missing and an extra repository key, a head behind its tip, local changes without a saved ref, failed sync and check, low floor, failed and unconfigured legs.
- X4. E1, changed. cargo target worker_rejoin::rejoin_refuses_unsettled_run_and_lifts_only_matching_hold. Asserts B3's observable result. Absent, duplicated and unresolved rows, a retry that succeeds.
- X5. E3, changed. cargo target worker_rejoin::rejoin_blocks_named_automatic_and_forwarded_placement. Asserts B4's observable result.

## Non-goals

Reattaching live runs, collecting finished ones, the sweep step and its receipt (HOST-REJOIN-ONBOARDING-RUNS-LIVE), the run owner behind the adapter (HOST-REJOIN-RUN-AUTHORITY), starting the gate from a timer, rolling out hosts, moving credentials, and a second liveness monitor.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E2 | An outage over 600 seconds latches with an episode and keeps its runs over later good probes; 600 seconds or less recovers as today; a legacy record with unresolved runs or an unknown duration latches; each latch is reported once; placement is as today. | X1 |
| B6 | E2 | Ready is published only when the latch, episode, maintenance, reachability and runs still match, after the attempt record is written. | X6 |
| B8 | E2 | The alert's summary names the latch and episode; its worker_host object keeps exactly today's keys. | X8 |
| B7 | E2 | A latched gated host stays rejoining through good probes until published; an ungated one is never held. | X7 |
| B2 | E1 | The steps run in order, each is recorded, and ready is published only when all pass; any failure leaves the host held with the reason. | X2 X3 |
| B3 | E1 | An unsettled or mismatched run inventory holds the host; only the matching episode lifts the hold. | X4 |
| B4 | E3 | A held host receives no command from named, automatic or forwarded placement. | X5 |
| B5 | E1 | A real outage ends in a held host, one successful rejoin record and only then new work. | judged: needs real hosts and a GO for the unit starts / the record of the episode is ok and the first placement is later than it / the record and the placement readback |
