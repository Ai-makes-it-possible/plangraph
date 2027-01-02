# plangraph systemd units

Use `systemctl --user` for the user units below. The WSL cache guard uses
a root system service and timer.

## 0. The deploy manifest

`deploy/manifest.toml` is the one table of what runs where. Every Git-tracked unit file under `deploy/` (any depth;
service, timer, socket, target, mount, path and the other systemd unit types, and their `*.in` templates) and every
binary target Cargo lists for the `rust/` workspace is named there. Coverage names a unit file by its path under
`deploy/` (`systemd/foo.service`, `pganchor/pganchor.socket`, `foo.service` for `deploy/foo.service`), so the same
file name in two directories needs two entries (`dir = "<subdir>"` outside `deploy/systemd`, `dir = "."` for
`deploy/` itself).

The same file lists the fleet setup components (`[[setup_component]]`): packages, site
inputs and folders that a host needs. The loader validates them together with the units,
so an invalid component refuses the whole manifest. See
[fleet setup components](../../docs/setup-components.md).

- A unit family lists its files, scope, host roles (`keeper`, `worker`, `wsl`, `all`), the env file names it reads
  (never values; `%i` for the instance of a template; a file outside the config directories as its absolute or `%h` path, spaces allowed: systemd reads the rest of the line as the path and does not unquote it) and its first-run check. A family whose files are templates
  (`*.in`, or `@ROOT@` placeholders) names its `[unit.installer]`: the tracked script (`via`), the command it runs (`step`), the unit names it writes
  (`renders`) and the installed timer or service it enables (`enable`); the family's `files` are sources, `enable`
  and `renders` are the installed names.
- A binary lists its package, bin, host roles and, in `install_paths`, every path a consumer runs it from, each with
  its roles; no list means only `~/.local/bin/<bin>`, and a binary run from two places lists both.
- Roles come from `PG_HOST_ROLES`, then `~/.config/plangraph/host-roles`, then the local registry entry's `env.PG_HOST_ROLES`.
- `not_deployed = "<reason>"` is the only way to leave a unit or binary out. Test helper and fixture binaries, such as the readiness probe fixture, take it too.

Two commands check it, and both are needed because the first filter matches test names only:

```sh
cargo test --offline --locked --manifest-path rust/Cargo.toml -p plangraph-cli deploy_manifest
cargo test --offline --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test deploy_manifest
```

They fail for a unit file or binary target the manifest does not name, for an entry whose file is not tracked, for a
program a unit runs (`Exec*`, any directory) from a path its binary entry does not declare for the unit's roles, for an
`EnvironmentFile` its entry omits, and for a template or `@NAME@` placeholder unit without an installer or with an
installer script Git does not track. An invalid escape, NUL, or invalid UTF-8 in
an executable path stops the scan with the unit and line number. The tests read Git and the working tree.

`plangraph deploy-status` shows how long an entry has been observed not live.
An unreadable sample leaves the host's status unknown and preserves pending
ages for its next successful sample. The landing guard still refuses an
unverified host.

Both forms of `plangraph resume-digest` and the daily landing report count the
same debt from the fleet ledger cache, per host: `deploy-not-live 3 (build 2, wsl
1)`. A host without a current observation makes the total unknown and is named
with its cause, for example `deploy-not-live unknown (build 2, wsl observation
stale)`. The causes are a missing, stale or outdated observation, `ledger unreadable`
and `sample failed:` with the first line of the reason. The daily report carries the total as `deploy_not_live` and the hosts as
`deploy_not_live_hosts`.

## 1. Files

| File | Role | Host |
| --- | --- | --- |
| pg-spawnd-serve.service | the spawner daemon; `pg-spawnd ready` asks it whether it can launch, see [installed is what runs](#installed-is-what-runs) | every host |
| pg-snapshot-pull.service | reader-host local plan copy refresh every 5 min | reader host |
| pg-snapshot-pull-health.service | journal alert when a failed pull leaves a missing or stale local copy | reader host |
| pg-snapshot-pull.timer | timer driving pg-snapshot-pull.service every 5 min | reader host |
| og-memory-copy.service + .timer | Refreshes the private Omnigraph outage copy every 15 min. Check age with `og-memory doctor`. | Linux hosts with Omnigraph configured |
| pg-host-link.service + .timer | Tailscale link to the coordinator | worker host |
| pg-fleet-series.service + .timer | Samples the local worker (the keeper reads the workers only) and publishes fleet history and writer placement evidence each minute with a fixed per-host delay | worker, WSL and keeper deployment roles |
| pg-host-ssh-link@.service + @.timer | SSH link and outage evidence for each configured worker | coordinator |
| pg-ci-watch.service + .timer | Rust CI failure scan and keeper fix tasks every 5 min; see [CI watch](../../docs/ci-watch.md) | CI watcher host |
| pg-merge-close.service + .timer | `plangraph merge-close --keeper-scope` applies eligible merged items every ten minutes through Keeper. The first pass seeds its durable cursors from Keeper evidence. The service uses `PG_URL` and a system `PG_TOKEN_FILE`. See [scheduled Keeper merge close](../../docs/keeper-operations.md#scheduled-keeper-merge-close). | keeper host |
| pg-merge-close-continue.service + .timer | Continues an outstanding pass from the legacy `--scheduled` command within its freshness window. | keeper host |
| pg-reconcile-merged.service + .timer | Hourly proposal-only dry run using a system Keeper token. Routing reads the `reconcile-merged` batch line from the service journal and the latest `watch.json` in the unit's state directory. | keeper host |
| pg-route-shadow.service + .timer | daily `plangraph route-shadow --days 14 --out-dir` at 00:20 UTC: one `route-shadow-YYYY-MM-DD.json` in `~/.local/state/plangraph/route-shadow` with the static-versus-utility rows, the pinned share and the failure rate per group; needs `PG_URL` and `PG_TELEMETRY_TOKEN_FILE` (a token file path) in `plangraph.env`; see [routing](../../docs/routing.md#route-shadow-comparison) | keeper host |
| pg-throughput-ready.service + .timer | Read live Keeper readiness every minute for the [throughput report](../../docs/throughput-telemetry.md) | keeper host |
| pg-five-numbers.service + .timer | Publish the [weekly landing metrics](../../docs/weekly-five-numbers.md) to telemetry and the evidence directory on Mondays | keeper host |
| pg-lane-cleanup.service + .timer | daily `plangraph lane-cleanup --apply` (delete finished branches and close ended probes); needs `lane-cleanup.env` (`PG_GH_REPO`, `PG_LANE_STATE`, `PG_LANE_DELETE_REMOTE`), the site config's App issuer and key file and the App remote; enable the timer only after the dry run was read; see [branch lifetime](../../docs/lane-lifetime.md) | land host |
| plangraph-container-runner@.service | `plangraph runner container serve` for one private repository per instance ([CI runners](../../docs/operations/ci-runners.md)); not installed by host-sync, enabled by hand after its configuration is written | build host |
| pg-owner-web.service | `plangraph owner serve`, the owner's write path of the web page. Activation is pending. See [owner web](../../docs/owner-web.md) and [notice readiness](../../docs/setup-components.md#owner-answer-notices). Needs `~/.config/plangraph/owner-web.toml` (template `owner-web.toml.example`). | keeper host |
| plangraph-keeper.service | Persistent daemon launched by `plangraph keeper-policy serve-merge-refresh` ([Keeper operations](../../docs/keeper-operations.md#scheduled-keeper-merge-close)). Set `PG_KEEPER_PYTHON` for a matching virtualenv. The [Keeper deployment smoke](keeper-deploy.md) checks the new invocation's startup record. The unit has `Restart=always`: the Keeper starts again after any exit that nobody ordered, and `systemctl --user stop` still stops it. On SIGTERM or SIGINT the journal gets one line `keeper: SIGTERM from pid N uid N: COMMAND`. | keeper host |
| pg-keeper-backup.service + .timer | daily keeper schema dump (restore test, ledger, 14 daily and 8 weekly kept, verified copies on the registry hosts that name a Keeper dump folder); see [keeper backup](../../docs/keeper-backup.md); needs `~/.config/plangraph/keeper-backup.env` (mode 0600, template `keeper-backup.env.example`) | keeper host |
| plangraph-projector.service | continuous projector run loop (30 s poll): attempts reach the keeper | keeper host |
| pg-quota-facts@.service + .timer | push the quota snapshot every 5 min to the worker named by the host-link instance; installed, no instance enabled while the feeder is dry; see [publishing](../../docs/writer-feeder.md#publishing-the-quota-snapshot) | keeper host |
| plangraph-claim-heartbeat@.service + .timer | renew the claims of one orchestrator profile that have live work every 45 min; installed, no instance enabled; see [claim heartbeat](../../docs/keeper-operations.md#claim-heartbeat) | keeper host |
| pg-oversight.service + .timer | Host findings and inbox heartbeat every minute | hosts with the timer installed |
| plangraph-agents-view.service + .timer | every 5 min the running agents of this host and, over SSH (`overflow-hosts.json`), of the other hosts, into `~/.local/state/plangraph/agents-view.json`; a silent host keeps its last rows marked with `collected_at` and `stale`. The unit restricts socket families, not addresses | keeper host |
| plangraph-pull-requests.service + .timer | every 2 min `plangraph pull-requests` writes `$PLANGRAPH_OUT/pull-requests.json`: every open pull request with the one reason it waits for; reads `render.env`, whose read-only token needs pull request, commit status, check and merge queue read access | keeper host |
| plangraph-land-queue.service + .timer | every minute `plangraph land-queue tick` judges every open pull request; without `PG_LAND_QUEUE_MODE=act` it only logs what it would queue; reads `render.env` and the optional `land-queue.env` (template `land-queue.env.example`); see [land queue](../../docs/land-queue.md) | keeper host |
| plangraph-quota-alarms.service + .timer | quota 50/75/90 % alarms from the gateway quota_snapshots to routing every 15 min (read-only; require `QUOTA_SNAPSHOT_DB` in `~/.config/plangraph/quota-alarms.env` to a read-only mount or copy of the gateway sqlite so no docker group is needed; the service fails if this setting is missing; `systemctl --user enable --now plangraph-quota-alarms.timer` on the gateway host after copying both files) | gateway host |
| plangraph-review-probe.service + .timer | probe every routed review leg in catalog rank order with a tiny OK prompt every 15 min (31 min maximum per run), booking down legs that fail and emitting a one-time `missing_manage_key` alert via `pg-spawnd check-manage-key` | spawner host |
| plangraph-render.service | one tick: follow the gated head, render the static page, check the stamp | render host |
| plangraph-render.timer | timer driving plangraph-render.service every 5 min | render host |
| pg-wsl-cache-guard.service + .timer | sample Windows free physical memory every three minutes and reclaim WSL page cache below the configured floor | WSL worker, system units |
| render.env.example | environment template for plangraph-render.service (paths, not secrets) | render host |
| plangraph-render.service.d/kg.conf.example | drop-in example: knowledge-graph sidecar endpoints | render host |
| plangraph-render.service.d/live-tree.conf.example | drop-in example with the live tree path set in `render.env` | render host |

## 2. Retired units

`plangraph host-sync` removes these unit files and clears their failed state:
`pg-land-train-tick` (D-7331); `plangraph-oversight-check`, whose checks run in
`pg-oversight` (see [oversight](../../docs/setup.md#keeper-oversight-timer)); and
`plangraph-projector-reconcile`, which needed a checkout directory no host has and
ran Python (D-7207).

Host-sync runs `systemctl --user reset-failed` for every failed `pg-*` or
`plangraph-*` unit whose file is gone, so a removed unit leaves no failed state.

Host-sync writes no site inputs. `pg-host-link`, `plangraph-prod-checkout` and
`pg-snapshot-pull` skip (condition not met) on a host without their environment
file or `reader.json`. A configured host that lacks the checkout the unit runs
from fails, and the failed-unit alarm reports it.

## 3. Paths

- `keeper.json` is the same file the keeper daemon reads.
- Optional `projector.env` (`%h/.config/plangraph/projector.env`) for `TEMPORAL_ADDRESS`/`TEMPORAL_NAMESPACE`.

## 4. Alarms

A mismatch becomes an open row in `projector_alarms` (`cleared_at IS NULL`); the next pass clears it when the condition is gone. See `docs/projector.md` "Operations".

## 5. Deploy note

This lane ships files only; install on the keeper host is a separate, gated deploy step.

## 6. Projector run loop

Install:

```sh
mkdir -p ~/.config/systemd/user
cp plangraph-projector.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now plangraph-projector.service
```

Run `loginctl enable-linger "$USER"` so the service runs with no login session.

Verify:

```sh
systemctl --user status plangraph-projector.service
journalctl --user -u plangraph-projector.service -n 20
```

Restart check:

```sh
systemctl --user kill -s KILL plangraph-projector.service
```

After `RestartSec` (5 s) status shows active again; `Restart=on-failure` restarts the loop on a signal exit.

Notes:

- Reads the same `projector.env` (`%h/.config/plangraph/projector.env`) as the projector.
- Does not replace the hand-run reconcile (see `docs/projector.md`).
- Production placement stays with the release/deploy item.

### Worker SSH link

Install `pg-host-link` in `~/.local/bin`. Install both
`pg-host-ssh-link@.service` and `pg-host-ssh-link@.timer` in
`~/.config/systemd/user/`. Each instance reads
`~/.config/plangraph/host-links/<worker-id>.env` with
`PLANGRAPH_SPAWN_STATE`, `HOST_LINK_OBSERVER`, `HOST_LINK_SSH` (the exact SSH
destination callers use), and `HOST_LINK_PEER` (the Tailscale hostname, DNS
name, or address). Run `systemctl --user daemon-reload` and
`systemctl --user enable --now pg-host-ssh-link@<worker-id>.timer`.
Use `pg-host-link ssh-status STATE_ROOT DESTINATION` before an SSH step to
report a confirmed outage. The local journal logs the evidence for host L1.
The monitoring user needs read access to the `tailscaled.service` journal.

On workers, install `pg-host-link.service` and `pg-host-link.timer` and set
`PLANGRAPH_SPAWN_STATE`, `HOST_LINK_ID` and `HOST_LINK_PEER` (the coordinator
peer) in `~/.config/plangraph/host-link.env`. Run
`systemctl --user enable --now pg-host-link.timer` after daemon reload.

The existing stall-watchdog timer delivers the outbox. In its
`~/.config/plangraph/watchdog.env`, move the existing bridge argv to
`PLANGRAPH_WATCHDOG_FALLBACK` and set `PLANGRAPH_WATCHDOG_DELIVERY` to the JSON
argv for `plangraph host-link-deliver`, using the binary's absolute path.
Set `PG_URL`, `PG_TOKEN_FILE` (a principal allowed to post keeper messages),
and `PG_HOST_LINK_SENDER` (that principal's name). The keeper endpoint must be reachable independently of the link under
test. Successful delivery uses the watchdog event ID as the keeper message ID.

Read-only SSH waiters can use
`pg-host-link ssh-wait STATE_ROOT DESTINATION -- COMMAND [ARG...]`. It retries
SSH transport failures up to three checks and reports the confirmed outage
time when the monitor has one. Use `ssh-status` to guard steps with side effects.
`pg-package-host --state` uses the same state directory to queue launches when
the selected SSH route has a confirmed outage.


## Host release binaries

Configure `host-sync.json` in the Plangraph configuration directory with the
absolute `repo` checkout path, the `github_repo` slug, this `host` ID, the
`canary` ID, and the absolute `shared_state` directory mounted on every
host. Set `whoami` and `spawn` to argv arrays for the Keeper identity check
and the spawner health check. For a spawner CLI invocation containing
`spawn --dry-run`, host-sync uses the configured CLI and its global
arguments to route a research card. The route must return an eligible local
leg and runs before Cargo admission. The card supplies the spawner's minimum
positive token estimate because the probe makes no model request. A site-specific
probe wrapper without the `spawn` subcommand still receives its configured `--dry-run`
arguments.
The identity check is asked again every two seconds for up to 45 seconds, the
time a restarted Keeper needs before it answers.
Host sync installs the release's eligible manifest files as regular files,
replacing checkout symlinks atomically. It enables and starts eligible user
timers and services. The release receipt's `units` map
records each file's installation, enablement and skip reason. Root-owned units,
rendered output and template instances keep their documented setup steps. The
optional `units` array publishes additional tracked definitions from
`deploy/systemd`, including files in that directory omitted by role selection.
Families shipped in other directories keep their manifest scope. Release
readback verifies explicit copies against the pinned definitions, with separate
activation requirements. Missing role information blocks the candidate before
checkout advance. Each family that lacks site configuration waits for those
inputs and names them in its receipt. Host sync can reconcile the family on the
same release once the inputs are available. This covers
the production checkout alert handler in `prod-checkout.env`, the snapshot
reader's `reader.json`, Omnigraph configuration in `og-memory.env`, and the
throughput, critical-path and quota observer environment files. Provision
the site values on the host. Host releases publish the current `og-memory` CLI
alongside its snapshot timer.

Host sync preserves operator-disabled timers and leaves masked families' files
and activation untouched, including template timers. The receipt retains
explicit copy requests withheld by a mask. `merge-close.off` under
`~/.config/plangraph` holds both merge-close timers, even if the marker is a
dangling link. Host sync suspends persistent and runtime enablement in their
original scopes and restores it when the marker is lifted. An authorized named
Keeper pass can run under the hold with a recorded decision that covers each
requested key. See [named merge-close pass](../../docs/keeper-operations.md#named-merge-close-pass).
The receipt reports
a restored companion timer when a service is the activation target. Install and
readback reject unknown enablement states for companion timers. An owner hold
suppresses activation of the associated service. An invalid hold record withholds
its family and names its timer in the receipt. Host sync disarms the old
landing-train timer before removing its installed definitions.
The dry run shows unit operations from the candidate revision. The
`keeper` host role includes the Keeper backup binary, and `with_keeper_backup`
adds it to another host; see [Keeper backup](../../docs/keeper-backup.md#install-keeper-host-after-the-merge).
Set PATH and the
pinned Cargo target in `host-sync.env` for the local build fallback. On a host with
several build drives the build runs in the target of the drive the placement chose, also
when the pinned target names another listed drive; a target on no listed drive is refused.

If a configured build mount is below the disk floor, a local release build
runs one cache-only reaper pass and then samples the mounts again. The pass
can remove Cargo targets from verified inactive run worktrees and
private run pools. It removes a reclaimed private run target's lease receipt
while holding the target lease.
Routine Cargo pool cleanup keeps a known terminal run's idle target for 24
hours, with the existing cancellation exception.
The same pass also inspects Cargo targets in finished hand-writer clones.
Those targets start in report-only mode and use the sweep timer's
`hand-writer-reaper.env` settings. The release log samples proposals in
`would_remove`, reports counts by reason, and lists the ten largest
eligible paths. The complete receipt is written to `host-sync-reap.json`
under the host's spawner state directory. The release log's `report_only`
and the receipt's `dry_run` describe the hand-writer gate. Run-cache
removals can appear alongside hand-writer proposals.
An unreadable or malformed hand-writer settings file skips hand-writer cleanup.
Host-sync still checks verified inactive run caches and publishes the cache
receipt with the settings fault, which also appears in the release log.
If receipt publication fails too, the release log includes both errors.
See [scheduled hand-writer cleanup](../../docs/pg-reap.md#scheduled-hand-writer-cleanup).
A remaining refusal reports the fresh measurements, reclaimed paths and
bytes, and why candidate targets were retained, including an error when the
reaper could not read safety authority. Dry-run reports measured
shortages as pending reclamation and remeasurement, without removing caches.

On the controller, set the optional `build_host` object to the absolute
`state_dir` and `bin_dir` of a compatible build host, available locally
through a trusted mount. Point `state_dir` at the host's Plangraph state
directory and `bin_dir` at its installed release binaries. The build host
runs `host-sync --install-release` for the candidate SHA and the same
Keeper backup profile before the controller cycle. The controller reads the
producer's receipt under its shared release lock and verifies the exact
activated SHA, release inputs and executable checksums. An absent or older
receipt permits a local build. An unreadable source or corrupt matching
release stops the cycle. The controller copies binaries from a matching receipt.

Only the exact main tip with green required checks can roll out. The canary
publishes a shared receipt after health passes. Every follower's timer cycle
checks that receipt for the same candidate revision before installing. A
`host-sync.json` without `canary` is refused with the name of the missing
setting and nothing is installed. Each failed binary, Keeper
whoami, or dry-run spawn probe gets one retry after a short pause. The installed
`pg-spawnd` runs a read-only state-directory probe within the command timeout.
Every release receipt must hold the controller programs `plangraph` and
`pg-spawnd`, and every read-back compares the installed bytes with it and reports
both paths and digests under `controller`; a receipt without one of them is
refused. The installed `plangraph` must answer `routing-policy required-seats`
with `[0,1]` for two test families. A `whoami` or `spawn` probe that names a
controller program runs the installed one, and the rollout stops when the probe's
`PATH` reaches another file first (step `controller-path`, restored, no revert).
Host sync counts a unit failure against rollout health when the unit was running,
starting or had a previous successful run. It checks the pre-install manager
and journal state and reports first-start failures separately in the journal.
`non_release_health_units` defaults to `["plangraph-review-probe.service"]`.
Oversight still monitors that service's failures. Set `[]` to include all units.

Newly failed release-health units get one user-manager start in a shared
30-second observation window. Only fresh failed reruns enter rollback and
fencing. A recovered unit produces a journal warning and, on successful
activation, an attended inbox warning that clears on the next healthy cycle.
An indeterminate unit produces a `NOT VERIFIED` finding and is checked read-only
on the next live cycle. If the follow-up journal cannot be saved, host sync
logs the write failure and still sends the finding to the inbox. Release
failure, recovery and re-probe inbox edits wait up to ten seconds for the lock.
A configuration refusal that still finds it held prints
`WAIT host-sync inbox: busy` and keeps its error and exit status.

Local activation errors restore the previous files and checkout for retry.
Rollback restores the previous symlink when a unit lived in a checkout. A
confirmed unit regression keys the revert request on a main landing between
the last receipted release and the candidate that changed the failed unit's
definition or its manifest row. An unchanged unit, conflicting ownership,
or a mix of unit and other health failures withholds the revert.
Once a host has a valid good receipt, the first health failure for a release
writes a shared `<sha>.pending` marker and rolls back. The next eligible
cycle tries that head again. Successful activation removes the pending marker.
A second failed health cycle on that head writes `<sha>.bad`, rolls back, and
requests a revert pull request. After an unconfirmed request, a later cycle
checks open and closed pull requests back to the original merge before retrying.
A Keeper schema change holds the release
before activation. The rollout test exercises that hold with an executable Keeper
migration registry. Read each host’s failures with
`plangraph oversight inbox --role attended-impl`.

A failed activation restores the previous checkout and captured artifacts.
Recovery retires a journal with an exact good receipt. When it cannot verify
publication through the recorded path or legacy policy, it restores the prior release.

Each cycle also applies the matching `configuration/hosts/<host>.toml` to
the worker service environment. The profile rollout verifies active service
processes after restarting units with stale values. Profile findings have
their own oversight entry so a healthy binary activation can proceed while
an operator investigates a missing drive or an environment mismatch.

#### Installed is what runs

Only a host whose `host-sync.env` sets `PLANGRAPH_RESTART_STALE_SERVICES=1`
restarts a service because its executable was replaced, and replaces a
hand-started spawner unit. Every other host lists such a service without failing
for it or recording it; `host-sync run --dry-run` there still shows what the
setting would restart. On every host the spawner is checked for readiness and an
interrupted replacement of its unit is finished. Without the setting, one spawner
fault is listed and is no failure: a daemon whose only fault is that it runs a
replaced program, under that program's own version. A spawner whose
installed unit is not enabled is asked for readiness only while it runs on a host
with the setting; a hand-started transient unit of that name is no enablement.
The host profile still restarts services whose environment changed.

After every timer run, including one that installs nothing, `host-sync run`
lists the running user services that `deploy/manifest.toml` names and whose
unit files are installed. Each WSL host-sync run first warns about an unhealthy
[`WSLInterop` registration](../../docs/setup-components.md#wsl-executable-interop).
A service whose main process executes a deleted file,
or another copy of a manifest binary than the one in `~/.local/bin`, goes
on a host with the setting through the apply step of
`--apply-release-restart`:

- An idle service is restarted. A service with a child process in its own
  control group is busy: it is left alone and tried again on the next run. Seat
  runs in their own scopes do not make the spawner busy. Each service's work is
  read directly before its own stop.
- A service whose executable cannot be read is not current. It is not restarted
  and the run fails.
- An error on one service is kept and the others are still handled; the run
  fails with all of them. The result is written while the rollout lock is held.
  A spawner whose enablement cannot be read keeps its first sighting, also when
  it runs and answers ready.
- `plangraph-keeper.service` is never restarted here; it is only reported.
- Oneshot services are not listed: their next start reads the new file.
  System-scope units are out of reach of the user timer.

The first rollout of this behaviour still runs in the old program; the next
timer run does the readiness check and, with the setting, the restarts.

Each service left on a replaced file is printed as `installed, not live: <unit>`.
On a host with the setting its first sighting is kept in
`~/.local/state/plangraph/installed-not-live.json`, and after 60 minutes the run
fails. `host-sync run --dry-run` lists the same without restarting or recording.
A failing run holds one `installed-not-live` finding open until a passing run
closes it. On a host, `readlink /proc/<MainPID>/exe` shows the file a service
runs.

`pg-spawnd-serve.service` is also checked for readiness on every run, also while
its restart waits for the daemon to be idle. A spawner enabled with or without
`--runtime` that is not running fails the run. Beside a hand-started transient
unit, either enablement link of the installed unit counts. The runtime link is
looked for under `XDG_RUNTIME_DIR`; a run that reaches the manager by its bus
address alone has none, so it asks the manager for that folder
(`systemctl --user show-environment`), else uses `/run/user/<uid>`.
A spawner that runs a replaced program and gives no answer is restarted first
and asked afterwards, on a host with the setting and no open run. Without the
setting, or with an open run, it is not restarted, and the finding names this
cause and `systemctl --user restart pg-spawnd-serve.service`.
`pg-spawnd ready [--socket PATH] [--receipt]` asks the serving daemon whether it
would start a launch: its executable, its state directory, the route adapter
(`PG_SPAWND_ADAPTER`, asked for its help), the launch adapter (the default one
must import the launch module and refuse an empty request;
`PG_SPAWND_LAUNCH_CMD` is asked for its help), the `claude`, `codex`, `agy` and
`opencode` files (`PLANGRAPH_<NAME>_BIN`, absolute after `~`, or `PATH`, each
executable by the daemon's user) and the gateway URL and a nonblank management
credential. It reaches only a socket in a private folder served by the same
user, and one 10 s deadline covers the exchange. The adapter questions leave no
bytecode in the checkout. The default adapters locate the installed checkout or use the host registry to resolve their import source. The receipt on stdout holds a
status, check names, states and the running version, to which the client adds
the serving process id (`pid`). It exits 0 when `ready`, 1
when `unready` and 2 when no daemon answers (`absent`); `--receipt` exits 0 for
every printed receipt.

A computer is held to what its own registry entry serves. `serves` on that entry
of `~/.config/plangraph/hosts.json` names the harnesses (`harnesses`) and says
whether it serves gateway legs (`gateway`). An unlisted harness, and the gateway
where `gateway` is false, answer `not_used`, which does not make the answer
unready. Without the field, or with a registry that cannot be read, all four
harnesses and the gateway are required. The daemon reads the registry at every
question. List a harness the computer is meant to run even while its program is
missing: the answer then names it. Placement does not read `serves`: a computer
refuses a leg whose program is missing or whose probe failed. Install this
release on every computer that reads a registry before any registry gets
`serves`, because an older program refuses the whole registry.

`plangraph setup apply --component opencode-path` writes
`PLANGRAPH_OPENCODE_BIN` to `~/.config/plangraph/plangraph.env` where
`~/.opencode/bin/opencode` exists and the daemon's PATH holds no `opencode`. A
line already there stays. Host sync applies it after installing a release; the
daemon reads it at its next start.

Host sync holds the answer against the main process of the unit. The `ready`
client adds the process id of the daemon it reached, as the kernel names the
peer of the socket, so a receipt from another process than `MainPID` is no
answer of the unit, also when that other daemon is current. The receipt has to
report the version that the main process's own file says
(`/proc/<MainPID>/exe --version`).

Host sync fails the run on an unready daemon and on another version than the
installed one. The one exemption is for a host without the setting whose daemon
runs a replaced program, that is, its main process does not execute the installed
file: a deleted or moved one, or the restored `spawnd-previous`. Such a daemon
passes when the receipt comes from its main process, reports the version of that
process's own file, and names no failed check (the replaced file still exists)
or `binary` `stale` as the only one. It is listed, also after a release that
changes the version. A program that cannot be asked for its version gets no
exemption. With the setting there is no exemption. A passing daemon of a
replaced program is listed and releases nothing; a ready daemon of the installed
program is logged as
`RELEASE UNIT pg-spawnd-serve.service host=<id> version=<version>`.

The unit reads `plangraph.env` and `hand-writer-reaper.env`. It stops with
`KillMode=process`, so seat runs outlive a restart and startup reconciles them.

On a host with the setting, a hand-started transient unit of the same name is
replaced without a manual step. Installation stops nothing: it installs, reloads
and enables the unit file beside the transient one (`systemctl --user enable <path>`). Before the first
change the restart step keeps a copy of the running program as
`~/.local/state/plangraph/spawnd-previous` and saves the transient definition,
pointed at that copy, in `~/.local/state/plangraph/spawnd-handover.json`. It
then stops the transient unit under a `KillMode=process` drop-in, which stays
until a stop has succeeded, and starts the installed one. If no daemon of the
installed unit answers, or the manager cannot say whether it runs, the previous
one is started again. Such a wait has one deadline of 120 s that all its queries
and the start order share, and is followed by one last reading of at most 5 s.
The installed unit is started with `--no-block`, so only that wait waits for it.
The saved definition stays until the installed daemon has answered ready;
one that answers unready stays in place, and each later run looks again. A run
that is killed in between is finished by the next one. It keeps the previous
daemon only while that unit is `active` with no queued job. It waits for a queued
stop and then brings the previous daemon back. It waits for a queued start or
restart of the installed unit without cancelling it, and that daemon stays only
if it then answers ready. After a job that ends while it is being asked about, the
state is read again: the installed daemon stays only if its unit is `active` and it
answers ready.

The worker liveness timer asks `pg-spawnd ready --receipt` over SSH on each
reachable worker, with 16 s of its own for the exchange. Only exit status 0 with
a complete receipt changes what is recorded about the daemon: every check and the
running version of a daemon that answered, `ready` only without a failed check,
and no daemon only as `absent` with the check `daemon` `absent`. Host sync reads
the same receipt. Anything else is a fault of the connection. It raises
`worker-host-daemon-unavailable` or `worker-host-daemon-stale` once per change of
that state, then `worker-host-daemon-recovered`; `stale` means that `binary` is
the only failed check. A tick starts no alert delivery after 40 s, so it ends
inside the service's 55 s; the rest stays queued, and a failed delivery goes
behind those not tried since. An outbox entry with an alert name that is no
regular file is moved to `watchdog/rejected` before the deliveries and reported
once. Every move into `watchdog/rejected`, also of an alert that Keeper refuses,
takes a name that is free there. It moves only the entry the tick scanned,
checked again under `watchdog/outbox.lock`, which publishing an alert holds too.
The host that runs the timer is covered by its own host-sync run.

#### Clearing a rollout marker

Run `plangraph host-sync --clear-bad REPO FULL_HEAD --reason "Verified probe recovery"`
using the configured rollout checkout. The command reads the local
`host-sync.json` by default and accepts a config path after the reason. Under the fleet
rollout lock, the command records the reason, host, time, and marker names in a
shared `<sha>.clear-*.json` audit entry and removes the health markers for that
head. The next scheduled cycle can attempt it again. Keeper schema holds and
existing revert requests retain their own records.


The tracked `plangraph-host-sync.timer` runs `plangraph host-sync run`. Replace
the hand-placed service and timer together so all scheduled cycles take the CI
and canary gates. Pending checks, a missing canary receipt, and an occupied
rollout lock defer the cycle. A successful activation clears prior findings.
Before the first controller cycle, run `plangraph host-sync run --dry-run [CONFIG]`.
It reads the exact remote `refs/heads/main` tip and checks prerequisites without
updating the checkout, taking a rollout lock, executing candidate probes, or
writing rollout state. Fetch the candidate commit separately if the preview
reports that the object is missing.
The timer reports a verified cycle as `at <main> installed <release>`. If main
advances during activation, the cycle exits nonzero and reports the newer tip.
The host keeps the healthy activation and its receipt for the revision it installed.

The rollout policy can register additional source checkouts in `checkout_mirrors`,
keyed by the name shown in the timer digest. Each entry needs an absolute `root`
accessible to the host running the timer. For a Windows-native checkout reached
from WSL, use its mounted root and set `git` to the absolute path of Windows
`git.exe`. Other mirrors can omit `git` to use the host's default Git executable.
Each clean `main` mirror advances to the same approved revision when its
`origin/main` agrees. `CHECKOUT` lines report the prior number of commits behind.
A dirty or detached mirror keeps its checkout and reports its distance.
`host-sync --check-release` on the primary checkout reads the local
`host-sync.json` policy and fails if a listed mirror differs from the primary
tracking tip. It reads the existing Git refs without fetching.
The timer looks for other checkouts of the same origin directly under each
mirror's parent and any absolute directories listed in `checkout_search_dirs`.
It logs each unregistered path once using a marker in the host's state.
A mirror failure is reported in the host-sync inbox and retried on the next cycle.
The cycle still attempts every other mirror and retains the primary activation.
The timer verifies the primary checkout's tracking tip after the mirror work
before reporting the whole cycle current.

Host sync reads the candidate's `.claude/settings.json` and deploy manifest
before moving main. A candidate release builds the hook programs together with
the release binaries before the rollout snapshot, or adds the ones a build-host
receipt lacks in the same stage; activation only publishes, and a staged set
without a registered hook program is refused. A release without a candidate CLI
copies the hooks when the verified build-host receipt covers them all and builds
them locally from the pinned candidate otherwise. Hooks are installed at their
manifest paths before the checkout advances. The programs also land in
`~/.local/bin` with the other release binaries for a release with a candidate.
`--install-release` installs the hooks for the supplied checkout and applies
`configuration/hosts/<self>.toml` when the registered local profile exists.
`--check-release` checks that the hooks are executable.

Host sync stages the candidate CLI and verifies its release digest before
asking it to plan and activate the candidate. The installed candidate also
serves later readback after its recorded executable digest verifies. Preview
reports planning that needs staged artifacts. Hosts with installers that predate
this handoff require a separately authorized schema-compatible bridge release.
Declare every command hook's destination in the manifest for all roles.
Use a literal executable path or the `sh -c '…; exec "$1" MODE' _ "$HOME/…"`
form in the settings so host sync can resolve the path without executing the hook.

After fast-forwarding the main checkout, run `host-sync --install-release REPO`
with the host's shared `CARGO_TARGET_DIR` in the environment. If activation
fails while refreshing the registry projections, the release install log
includes the [registry field diagnostic](../../docs/fleet-sync.md). The local release build runs at [build priority](../../docs/operations/run-priority.md).
On the first
rollout, build the entry point with
`cargo build --manifest-path REPO/rust/Cargo.toml --release -p plangraph-cli --bin host-sync`.
The manual installer publishes
every binary a workspace crate marks in `[package.metadata.plangraph]`
(`host-binaries`; `optional-host-binaries` for the keeper backup): today
`pg-spawnd`, `pg-disk-hygiene`, `pg-worktree-sweep`, `plangraph`, `fleet-msg`, `turn-budget-hook`, `pg-telemetry` and `pg-ctx`,
and a new crate ships by marking itself. It writes them to
`~/.local/bin` and records the installed Rust tree in
`${XDG_STATE_HOME:-$HOME/.local/state}/plangraph/release-built-tree`.
Keep `~/.local/bin` on the landing and pre-push workers' PATH.
The binary install precheck looks for Cargo on PATH and in the host rustup bin
directory. Readback invokes `host-sync --check-release` and requires both a
successful exit and a matching release receipt.
When a healthy build mount is below its floor, the Linux release build reclaims
finished targets and retries admission once, even if another mount is unreadable.
When the installed candidate differs from the CLI checking the release, the
handoff sends the requested readback scope to the digest-verified candidate.
Full and receipted checks verify installed units. Artifact-only checks verify
the release receipt, binaries and hooks.

On Linux, host-sync publishes the process reader in `~/.local/bin` with
disk hygiene. `host-sync --check-release` verifies its user artifact digest and
reports the live protocol result in `process_reader_current`. After verifying
the user release, an operator of a previously enrolled host should remove the
old capability-bearing executable at `/usr/local/libexec/pg-process-cwds`.
Inspect the first
hygiene preview and authorize deletion through the host configuration before
expecting the timer to reclaim files.
The controller's `host-sync --release-receipts` verifies artifacts concurrently
within the fleet deadline using each host's installed Plangraph client.
The same read reports each manifest unit's `unit_health` for
[Keeper's deploy gate](../../docs/keeper-deploy-gate.md#proof).

A release that changes the push gate goes binary first: stage the approved
head in a disposable checkout, run `host-sync --install-release` and then
`host-sync --check-release CHECKOUT HEAD`, and only after that readback
advance the hook checkout. `plangraph landing verify-hosts REPO HEAD` then
checks each roster host's hook bytes, stamped binaries and the `plangraph` its
configured push-worker `PATH` resolves; a failed step keeps the old hook in
service, and a retry starts a fresh attempt on the same release head.

Install matching builds of the worker tools before enabling build mounts. In
the worker service's effective environment, run `pg-spawnd host build-target`
and export the `primary` from its JSON as `CARGO_TARGET_DIR` before invoking
`host-sync --install-release`.

A normal `host-sync` run with a data checkout also copies
`router/ops/fleet-launch-policy.json` to
`${XDG_CONFIG_HOME:-$HOME/.config}/plangraph/fleet-launch-policy.json`, the
copy `pg-spawnd` reads on hosts without that checkout. Run
`host-sync --install-host-policy SOURCE` on a host that has no router data
checkout, after copying the policy to it. A failed install prints
`FAIL host policy: ...`; `pg-spawnd host check-spawn-host` names the same setup
step when no policy is installed.

An authorized release install also writes a JSON receipt alongside the tree
stamp with the build commit and the SHA-256 digest of every published binary.
On Unix, the installer sets executable permissions on the staged file before
replacing the installed binary.
Run `plangraph host-sync --check-release REPO FULL_HEAD` on the target host
to check the pinned checkout and installed files in one read-only invocation. A
host with the `keeper` role checks the Keeper backup binary without a flag;
`--with-keeper-backup` adds it on another host. The check reads the
receipt under the release lock and requires neither Cargo nor the build cache.
It exits nonzero for a missing or stale receipt, an install in progress, or
different binary bytes. For an older install with only the tree stamp, retry
the authorized installer to build and republish the expected files. Fleet
artifact readback supplies the host boot identifier for Keeper's installation
watches. For live evidence, record the configured unit and run the deployment smoke check.


The manifest-driven host deployment runs `host-sync --install-env` before enabling
disk hygiene and worktree sweep. On disk-hygiene workers,
`plangraph host-sync --install-env disk-hygiene` creates
`~/.config/plangraph/disk-hygiene-service.env` with the checkout at
`~/code/plangraph`, its `.claude/worktrees` directory and
`~/.config/plangraph/pins.json`. The pins producer must publish that file
before the first tick. The `worktree-sweep` family generates `worktree-sweep.env`
with the checkout, pins and worktree roots. The sweep loads existing site settings
from `disk-hygiene.env` after those defaults, including its claims reader and token.
Both disk units read `plangraph.env`, `host-link.env`, `disk-hygiene.env`,
`hand-writer-reaper.env` and `disk-hygiene-service.env` in that order.
The installer supplies the commented hand-writer template when the file is
absent and preserves existing settings. Use [work places setup](../../docs/setup-components.md#work-places)
to give both units the same checkout roots as the reaper. Configure
`PLANGRAPH_BUILD_MOUNTS` in the per-worker
`plangraph.env` and give the long-lived worker the same environment.
See [disk admission and build mounts](../../docs/operations/spawner-disk-admission.md)
for filesystem requirements and rollout checks.
The disk hygiene unit journals one JSON line per pass, with counts and the path
of `disk-hygiene.json`; that report holds the candidates, paths and reasons.

On the WSL worker, preview the system install with
`plangraph host-sync --install-wsl-guard POLICY HOST --dry-run`. The plan
lists the unit and environment paths and reports whether the root executable
is ready. From the account that installed the release, an operator runs
`sudo install -o root -g root -m 0755 "$HOME/.local/bin/pg-spawnd" /usr/local/bin/pg-spawnd`,
then runs
`sudo "$HOME/.local/bin/plangraph" host-sync --install-wsl-guard POLICY HOST`. The installer
checks the executable, installs the units and writes the memory floor if its
file is absent. The policy's default floor is 20480 MiB.

For a Windows-memory WSL worker, run
`plangraph land-train deploy-host --op check --unit pg-wsl-cache-guard.timer --repo CHECKOUT --rev LANDED`.
The read-only check validates the installed root executable and checks for an
effective positive `PG_WSL_FREE_MB` when it can read the service environment.
`plangraph host-sync --install-wsl-guard POLICY HOST --dry-run` lists the root-owned
receipt at `/etc/systemd/system/pg-wsl-cache-guard.env-present`.
When the file is private, the check can report presence from visible file
metadata or that receipt and leaves floor verification to the privileged
operator. Older installations with a hidden environment path need a receipt
from the approved installer. On a native Linux worker,
check the disk hygiene family. After the approved WSL install, read back
`systemctl cat pg-wsl-cache-guard.service pg-wsl-cache-guard.timer` and
`systemctl list-timers pg-wsl-cache-guard.timer`. Check the first sample with
`journalctl -u pg-wsl-cache-guard.service`.

After verifying the new system timer, retire the temporary user timer in the
same deploy with `systemctl --user disable --now plangraph-ws-cache-guard.timer`
on the host where it ran. Check `plangraph-disk-clean.timer` for overlapping
cleanup roots before enabling the disk hygiene timer.


On the keeper host, the release install includes the Keeper backup binary by the
host role. The first such release is still staged by the older installed program:
[opt in for it](../../docs/keeper-backup.md#install-keeper-host-after-the-merge).
Run `host-sync --install-env keeper-backup`. It creates the mode-0600 env file
from the empty connection fields in `keeper-backup.env.example`. The approved
key-placement session supplies the database credentials before the backup
unit is verified or enabled.


On the OmniRoute gateway host, run `host-sync --install-env quota-alarms`.
The installer uses `QUOTA_SNAPSHOT_DB` when supplied, then an explicitly
configured `OMNIROUTE_DATA_DIR`, then the host mount backing `/app/data`
when `QUOTA_GATEWAY_CONTAINER` is set. For an unmanaged local gateway it
looks in `~/.omniroute` and `${XDG_DATA_HOME:-$HOME/.local/share}/omniroute`.
It verifies that `storage.sqlite` can supply quota snapshots and reports the
searched paths on failure. The service opens the selected file read-only.


On the orchestration host, setup component telemetry prepares the collector and
weekly report environments. Host sync previews any missing settings files even
when a candidate release needs its own manifest parser. It applies this step after
publishing the release binaries and records settings in the rollout restore set. The collector
waits while that journal is active. The installer derives the lander's repository identity from the `origin`
remote of `~/code/plangraph` and sets the project to `plangraph`. The unit
reads the keeper reader's default published snapshot at
`~/.local/share/plangraph/plan.snapshot.json`. The checkout's
`refs/remotes/origin/main`, the lander's SQLite database and the snapshot
must be available before the first throughput tick.

### Keeper deploy smoke

See [Keeper deployment](keeper-deploy.md) for the guarded restart, registry,
smoke checks, and recovery when the candidate Keeper is unavailable. The smoke
success message goes to stderr so the train receives the invocation ID on stdout.
After a native schema migration commits, startup verification can take up to
180 seconds. A failure names the startup step and reports the committed change.

### Ready-built programs

A host whose entry in the fleet registry `hosts.json` says `"build": "receive"`
never compiles a release: it installs the programs the rollout canary built.
`receive` is the only value, and any other stops the release. A host without the
field builds as before. A receiving host ignores `build_host`. Add the field only
after every program that reads the registry comes from a release that knows it;
an earlier one refuses the whole registry.

The canary keeps a set once its release is installed and healthy, before it
publishes its receipt: `release-sets/<commit>/` in its Plangraph state
directory, with every program its release installed, the Keeper backup included,
and `set.json`, which names the commit, the target triple, the GNU C library
version and the sha256 of each program. It does so only when its registry lists a
receiving host, keeps the newest three sets and compiles then whatever its own
release leaves out. A failure files one `host-sync.keep-release-set` finding on
the canary, whose release stays; a later cycle that keeps the set clears it.

The receiving host reads the set over the fleet's SSH route to the canary with
`plangraph host-sync --release-set <commit> [program]`. It compares the commit,
the target and the C library (an older library on the canary is accepted), then
every sha256, before it changes any file. It takes every program of the set, also
a hook only a newer release's CLI can list; a host without a Keeper leaves the
Keeper's own programs out. Activation, its checks and rollback
are those of any release. The release's own CLI runs from the set before the
change, so a shared library the programs need and the host lacks stops the
release there. A receiving host takes the same set for `--install-release` and
for the refresh of its main checkout, with the canary named in `host-sync.json`.

While the canary has no receipt or set for the commit, the cycle prints
`DEFER host-sync: waiting for the release set` and exits 0. After 60 minutes
without a usable set it files one `host-sync.release-set` finding and exits 1
until a set arrives, which clears the finding. A set that does not match files
the finding at once. The 60 minutes start at the first cycle that found no usable
set, whichever commit was the tip then.

## Feeder live starts

`deploy/manifest.toml` lists `pg-feeder` for `keeper` and `worker` hosts: every writer
computer gets its own timer. Which one of them may start a writer is said below.

The shipped unit is dry: scheduled ticks run
`plangraph feed --once --dry-run --record-shadow --live-facts`, and such a tick
starts nothing. Live starts need a separate change of the unit's command, which
drops `--dry-run`, `feeder-live.toml` on tower-1 and the decision that file
names; `feeder.off` is stronger than all three.

With that change, only the one computer that `live_host` of
`deploy/feeder/policy.toml` names may start a writer; every other one stays dry,
and so does every computer while the value is missing or empty. A tick given
`--policy` never starts. On the named computer,
`~/.config/plangraph/feeder-live.toml`, which a person writes there, decides:

```toml
live = true
decision = "D-<number>"        # the decision whose row permits live starts here
starts_per_hour = 2
writers = 2                    # at the same time, parked writers included
projects = ["plangraph"]
```

The number alone permits nothing. The row of that decision in the log named by
`PLANGRAPH_BASE_DECISIONS_FILE` (set it in `plangraph.env`) must hold
`Feeder-Live: <host id> <full commit id>` for this computer, and the installed
release must be that commit or a later one on main. See
[live starts](../../docs/writer-feeder.md#live-starts).

All five lines are read on every tick. Without the file, with a file that cannot
be read or parsed, with `live = false` or without a decision number, the tick runs
dry: it records its shadow decision, claims nothing and starts nothing. The row
names the reason in `live.held_by`. `feeder.off` is stronger than the file: while
it exists no tick starts a writer, and a start that is already claimed gives its
claims back. Every start is written to
`~/.local/state/plangraph/feeder/starts.jsonl` with its items, computer, reason
and the free CPU, memory and disk that were read.

Check the effective `ExecStart` with `systemctl --user cat pg-feeder.service`. A
local override that drops `--record-shadow` leaves the oversight without a shadow
record, and the `feeder.shadow` check reports it.
The dry trial rechecks the local stop file and trial setting immediately before replacing its waiting record.

`feeder.off` stops live starts and withdraws trial picks. Host sync enables the feeder timer whether
or not the marker is there, so the dry decisions go on; the program reads the
marker before each live start. A hold that an earlier release left for this
timer is lifted by the next release. To stop the timer itself, disable or mask
it: host sync leaves both as they are.

Keep both merge-close timers inactive and the merge-close marker present while
rehearsing or installing the additive Keeper deployment schema. See the
[native deployment schema procedure](../../docs/keeper-postgres.md#native-deployment-schema).

## Writer PostgreSQL test fixture

The worker-only `plangraph-writer-test-postgres.service` owns the scratch
cluster under the writer's Plangraph state directory. The site package
provisioner supplies PostgreSQL 16. Run
`plangraph host-sync --install-env writer-test-postgres` from the Plangraph
checkout as the writer account before installing the release. The installer
preserves a healthy cluster and writes its assignment mode 0600 after a
successful bootstrap probe. Its Unix socket is private to the writer.

Release activation enables the unit and starts the foreground postmaster.
After restart, publish fresh writer readiness and execute the scoped Keeper
selector. See [writer fixture readiness](../../docs/host-tools.md#writer-postgresql-test-readiness).
