# deploy/

Static templates for the hosts that run plangraph: systemd user units (`systemd/`) and an `nginx/`
example for the plan page location. Nothing here installs itself;
see `systemd/README.md` for the unit inventory and the gated install procedure.

## Live page

The `plangraph-render.timer` republishes the static plan page every five minutes. The service uses the `plangraph` executable installed by host-sync at `%h/.local/bin/plangraph`.

1. `plangraph live-page follow` fetches `origin/main` and scans up to 20 first-parent commits for the newest green head. A completed, successful run must attest its exact SHA and repository on `main` for a push or under `gh-readonly-queue/main/` for a merge group. The workflow path defaults to `.github/workflows/tests.yml` and can be pinned with `PLANGRAPH_CI_WORKFLOW_PATH`. A single GitHub request per commit checks these attestations, including when a newer push run is pending.
2. `plangraph live-page export` verifies that the live checkout is at the recorded green SHA and exports a Git archive into `render-tree` beside its state file. It prints the ten-character SHA for `PLANGRAPH_BUILD_SHA`. The service renders into a temporary file with `PYTHONPATH` pointing at the exported source. The service then calls `plangraph live-page publish --page TEMPFILE`, which requires a nonempty file containing `</html>` and overwrites `plan-cdn.html` in place. The bind mount keeps serving that inode.
3. `plangraph live-page check` compares the served build stamp to the followed head after every attempt. If it is stale past `PLANGRAPH_ALERT_GRACE_S` (1800 seconds by default), it sends an alert once per head and rearms when the page catches up.

`follow` starts a 24-hour clock when main has commits ahead of the checkout or when a fetch or Git command fails. A move to a newer commit or a successful fresh comparison with no commits ahead clears the old clock. After 24 hours, follow files an incident on `PLANGRAPH_ALARM_ITEM` (default `plangraph:PH-UI-STABLE`) and runs `PLANGRAPH_ALERT_CMD` if set. Failed deliveries are logged and retried. Provide an L1 or router token in the file named by `PG_TOKEN_FILE`. The optional alert command receives the alarm line as its last argument. Git, GitHub, archive extraction, and alert commands are limited to 60 seconds each.

An answer under another repository name than `PLANGRAPH_REPO` (GitHub forwards a renamed repository) is its own failure: `follow` reports `repository_renamed` with `setting` and `answered`, keeps both names in the state file, and alarms once per pair through `PLANGRAPH_ALERT_CMD`.

An alarm that cannot be delivered is an oversight finding in the `attended-impl` inbox: `live-page.alarm-command` when no alert command is set or it fails, `live-page.keeper-incident` when the incident is refused. A later delivery on the same way closes it.

Keep `PLANGRAPH_STATE` outside `PLANGRAPH_OUT`. It defaults to `$XDG_STATE_HOME/plangraph/live-follow.json` or `$HOME/.local/state/plangraph/live-follow.json`. Store the read-only GitHub token in the file named by `PLANGRAPH_GH_TOKEN_FILE`, using `GH_TOKEN=…`. The installed gate passes that value only to `gh` in its environment. Every nginx location of the pages requires authentication because they hold the private Keeper snapshot.

On the render host, edit `~/.config/plangraph/render.env` using `systemd/render.env.example`, then run `plangraph setup apply --component plangraph-render`. Setup backs up replaced unit files, keeps service drop-ins such as `kg.conf`, and starts the timer. Settings in `render.env` take precedence over drop-in `Environment=` assignments. Remove any old empty `EnvironmentFile=` directive in `live-tree.conf` so the unit reads `render.env`. Use `plangraph setup check --component plangraph-render` to verify the installation. The shared unit setup installs the files of this component's own unit family and takes no separate dependency unit.

### Local graph libraries

The web container serves a folder, so the pages, their data and the graph libraries come from us. After `plan-cdn.html`, `publish` builds one complete release and switches to it in one step:

```text
$PLANGRAPH_OUT/site/            mount this folder read-only
  current -> releases/<id>      relative link, replaced by a rename
  releases/<id>/index.html, assets/     the interface built from ui/
  releases/<id>/*.json                  its data files
```

Mount `site/` itself, so that `current` is followed inside the mount. The pages load everything by relative address, so the folder can be served at any path, the root included. `nginx/plan-page.conf.example` serves it at the root: every path needs the login, there is no folder listing, `index.html` and the JSON files are sent with `Cache-Control: no-cache`, and the files under `assets/`, which carry a hash in their name, are long-lived. While `current` does not exist, the root still shows the single file `plan-cdn.html`. `/plan` and `/plan/` redirect to `/`, so old links keep working. Create `$PLANGRAPH_OUT/site/` as the render user before the web container mounts it: a container runtime that creates it as root leaves the publisher unable to write it.

The `live_page` tests of `plangraph-cli` check the example and the render units. A text check accepts only `auth_basic "plangraph";` in every location that serves files and refuses `auth_request off`, `satisfy any`, `allow` and `include`. A second test runs the example in a real nginx and asks every location without an account, with a wrong one and with the right one; a new location needs a case there. Without nginx on `PATH` that test prints a `SKIP nginx` line, except on a GitHub-hosted runner: there it fails. The tests read the deploy files in a simple form only and name the file and line that leaves it: no line ends with a backslash, a quoted string ends on its line, and an `Environment=` line holds one assignment.

A release is written into a temporary folder below `releases/`, checked, synced, renamed and only then linked. A stop at any point leaves the old release served, and the next run removes what was left. The three newest releases stay, among them the one served before the switch. Each release also carries the `assets/` files the kept releases brought, so a page loaded before a switch still finds its own; `$PLANGRAPH_OUT/web-assets/` lists them, outside the mount. Publications of one site take turns through a lock beside it in `$PLANGRAPH_OUT`. The folders are mode 0755, batch evidence is 0640, and other files are 0644.

| Data file | Source |
| --- | --- |
| `plan.json` | the plan snapshot inside the rendered page, with `keeper_read_at` after the publisher confirms the snapshot head directly with Keeper, and [deployment progress](../docs/specs/WEB-NEXT-PROJECT-LIST.md#state-and-ownership) from that snapshot, including zero totals for projects and tracks that have items but none done |
| `groups.json` | the private file named by `PLANGRAPH_WEB_GROUPS` |
| `agents.json` | `pg-spawnd agents-view --publish`: the list `--write` stored, masked again with the current private-word list and secret redactor |
| `batches.json` | Opt-in owner file. Shows recent writer and controller receipts and older unresolved waits and breaks on Now, with reasons for missing stages. |
| `resource-history.json` | the last 24 hours of existing agent-view readings, loaded when Now opens ([resource history](../docs/specs/WEB-NOW-RESOURCE-HISTORY.md)) |
| `telemetry.json` | read-only aggregates from the [telemetry stores](../docs/specs/WEB-TELEMETRY-PAGE.md), loaded when Telemetry opens |
| `pull-requests.json` | `$PLANGRAPH_OUT/pull-requests.json`, written by its own timer |
| `kg-export.json` | `$PLANGRAPH_OUT/kg-export.json`, beside `plan-cdn.html` |
| `settings.json` | service-reported settings and registry limits read by each computer, as listed in `configuration/settings-page.toml` ([settings page](../docs/settings-page.md)) |
| `project-progress.json` | the [findings on Now](../docs/owner-web.md#project-standstills-on-now) from Keeper readiness, the agent list, registered Git checkouts and the feeder shadow decision |
| `readers/<login>/plan.json`, `groups.json`, `project-progress.json` | for each login of `[readers]` in the file that `PLANGRAPH_WEB_READERS` names (`owner-web.toml`, or a file with only that table): the fields of that login's projects, with deployment dispositions and totals computed from that login's own project rows |

The reader files are of no use until the web server picks them by the signed-in name and refuses a reader every other file: without that step each login still gets the whole plan. The step is in `docs/specs/WEB-LOGIN-AND-USER-PROFILES.md`, "Hand-over". A file of readers that cannot be used gives no reader files and one alert.
Both interface modes produce reader files. Project progress is published when `PG_TOKEN_FILE` is configured.

The publisher uses `PG_TOKEN_FILE` from `render.env` to confirm the Keeper read and records it beside its private state. If the read fails, the publisher logs the reason and the same plan head retains its previous read time. A head with no confirmed read shows “Last check unknown”. The build stamp tooltip gives the snapshot generation timestamp as the last plan change. The publisher records the groups source file's modification time as `source_modified_at` in `groups.json`.

The publisher tries `$HOME/.local/bin/pg-spawnd` after a PATH lookup miss only when HOME is set and nonempty.

The Settings publisher reads computer registry limits from the private agent inventory.

A missing input file is left out where its consumer supports omission. Telemetry retains its chart definitions and names missing sources. A file that is no JSON object is left out and alerted, as is `agents.json` when that publication step fails. Without a readable `plan.json` with its items the interface is not switched. A source that is a link or no regular file refuses the release. Nothing else from `$PLANGRAPH_OUT` or from the build reaches a release.

The publisher checks for the private word list before publication and again after a failed publication. If it cannot read the list, it removes `settings.json` from the kept releases.

The publisher can reconcile [settings edit requests](../docs/settings-page.md#edit-a-setting) during a release or on demand with `plangraph live-page publish-settings`.
Publishing settings proposals stays off, with credential setup deferred to a separate step after the owner approves it.

The interface is built from `ui/` of the verified export with `npm ci --ignore-scripts` and `npm run build`: Node 22.18 or newer on the unit's `PATH`, at most 5 minutes, at [build priority](../docs/operations/run-priority.md). npm gets `PATH` and `PLANGRAPH_BUILD_SHA` from the service, an empty home of its own (`npm-home/`) and its own package cache (`npm-cache/`) beside the state file, and no user or global npm configuration. Both steps run inside bubblewrap, started as `/usr/bin/bwrap` (the host must let that path create user namespaces): npm sees the exported `ui/`, `npm-home/` and `npm-cache/` as its only writable folders, `/usr`, `/bin`, `/lib`, `/lib64` and a few files of `/etc`, and read-only the node installation of the `npm` on `PATH` (a system package below `/usr`, or a folder with `bin/` and `lib/node_modules/npm` that holds neither the home nor the state folder); the `node` on `PATH` must lie in that folder or below `/usr`, and `npm-home/` and `npm-cache/` must be real folders of the account, not links. `npm ci` has the network, `npm run build` has none. When bubblewrap or `node` does not start in the jail, or one of these rules is broken, nothing is built, the last good build is served and one alert is sent; this fault of the host is not recorded as a failed build, so every publication tries again and a repaired host builds on the next one. A build is accepted only when `index.html` has the root element and a script, every file it names exists, and there is nothing but `index.html` and `.js`, `.css`, `.woff2`, `.svg` and `.png` files under `assets/`. The result is kept in `web-builds/` beside the state file under the hash of the content of `ui/`, so an unchanged `ui/` is not built again. When the build fails or is refused, or npm is missing, the last good build is served with fresh data, one alert is sent per content and the same content is built again only after an hour; the output of the failed step is in `web-builds/failed.log`. Without any build nothing is switched. A verified tree without `ui/package-lock.json` is alerted and does not fail the unit.

`plangraph ci ui-check` runs the interface's own tests through the same jail, on a copy of the committed head, with the downloaded browser outside that copy and writable only during installation ([interface checks](../docs/ci-gate.md#interface-checks)). After rollout, [Connected applications](../docs/ui/CONNECTED.md) describes the anonymous audit and the owner observations needed before retirement.

Batch publication defaults to off. To enable it, replace the nginx example's exact `/batches.json` refusal with the [owner restriction in the hand-over](../docs/specs/WEB-LOGIN-AND-USER-PROFILES.md) and set `PLANGRAPH_WEB_BATCHES_OWNER_ONLY=on` in the publisher environment. Make the two changes together and install the owner restriction before starting the publisher. An unrecognized value leaves publication off and logs a warning. Disabling publication or losing the private-word list withdraws the file from every kept release.

Give the nginx worker the render service's effective group, using the same numeric GID in a container. Keep membership in that group restricted to the accounts authorized to read batch evidence. The publisher creates `batches.json` with mode 0640 and leaves group assignment to the operating system. An unsafe batch file in a retained release is withdrawn and stops the release with a fault.

`PLANGRAPH_WEB_MAIN=old` is the way back: the next publish writes the old page as `index.html` with `lib/` (both graph libraries and their licences) in place of the interface. Unset or `new` means the interface. An invalid value stops publication with exit status 2. A release that fails ends the command with status 1 and alerts through `PLANGRAPH_ALERT_CMD`. By then the publisher has written `plan-cdn.html`.

A server that still mounts the single file `plan-cdn.html` keeps using the CDN by default. Create `$PLANGRAPH_OUT/lib/` as the render user before the web container mounts it. If the directory is missing, the container runtime can create it as root. With `PLANGRAPH_LOCAL_LIBS=1`, a directory the render user cannot write causes the entire publish to fail and leaves the live page stale. Once the server serves the directory with the same login rule, `PLANGRAPH_LOCAL_LIBS=1` makes the publisher copy Cytoscape and elkjs with their licences from the verified export and point the script tags at `lib/FILE?v=HASH`, the first 12 hexadecimal digits of the library's SHA-256. If either script tag is missing or repeated, publication keeps the original HTML and logs a warning.

The export provides Cytoscape and its licence under `vendor/`. The publisher reads elkjs and its licence from `tests/browser/assets/` and serves them as `lib/elk.bundled.js` and `lib/LICENSE.elkjs`.

## Host Bootstrap & Spawner Setup

`bootstrap.sh` (Linux) and `bootstrap.ps1` (Windows) are the one plangraph-owned worker-online procedure.
Preconditions: install Python and plangraph, install required runtime and agent packages, sign in and set up trust for SSH yourself.
AutoOS is optional, only with `--autoos-root` / `-AutoOSRoot`; no discovery or environment dependency.
`--skip-autoos` / `-SkipAutoOS` remain compatible; `requirements-host.json` lists optional AutoOS components.

First a human runs the worker dry-run below and reviews per-rule counts from `stall_watchdog tick --dry-run`.
The existing no-findings status means count zero. Bootstrap dry-run only runs that read-only tick and prints
intended commands: no setup, catalog init, directories, config, units, tasks or systemctl changes.
Then a human or explicitly pre-authorized agent runs normal bootstrap: count, optional AutoOS, catalog init,
watchdog install, stopping on failure. Without authorization an agent stops after dry-run and reports the normal command.

Usage:
```powershell
# Windows PowerShell
.\deploy\bootstrap.ps1 -DryRun
.\deploy\bootstrap.ps1
```
```bash
# Linux
./deploy/bootstrap.sh --dry-run
./deploy/bootstrap.sh
```

On Linux and WSL, run `bash deploy/bootstrap.sh --language-servers-only`
from the host checkout after sync. The installer uses the repository Rust
toolchain and a pinned Pyright release. Fleet sessions need the Rustup bin
directory and `$HOME/.local/bin` on PATH, with Node.js available for Pyright.
Append `--dry-run` to print the install commands.

Normal bootstrap calls `python3 -m plangraph.spawner.stall_watchdog install --host linux`, which creates user
units and enables `plangraph-stall-watchdog.timer`. On Windows,
`plangraph windows-watchdog-install CHECKOUT PYTHON` creates the recurring **Plangraph Stall Watchdog** scheduled task.
The Windows bootstrap checks `PLANGRAPH_BIN` or the CLI on PATH for installer support.
If needed, it builds the CLI from the checkout with Cargo. The Python install entry point
uses that same executable to register the task.
These persistent steps require human action or explicit pre-authorization; no sudo or linger workaround.
On the orchestrator, separately run the same dry-run/review/authorized bootstrap to create units; the remote
timer stays disabled: enrollment never enables it. On the orchestrator, run `bootstrap.sh --probe-host NAME --probe-config FILE`
(PowerShell: `bootstrap.ps1 -ProbeHost NAME -ProbeConfig FILE`), first with `--dry-run` / `-DryRun`.
Probe enrollment requires POSIX (including `pwsh`); native Windows is rejected before config access because POSIX private modes are required.
Probe arguments run enrollment only, even with install flags: no unit creation or watchdog tick occurs.
FILE must be an existing private operator-managed `watchdog.env` with one `PLANGRAPH_PROBE_HOSTS` assignment.
Enrollment only adds the host once; it does not run worker setup or SSH. A human sets root/notify config, reviews it, then
explicitly runs `systemctl --user enable --now plangraph-remote-probe.timer` after approval.
See [remote probes](../docs/operations/spawner-remote-probes.md) for config semantics.
This supersedes HOST3's AutoOS requirement only for these steps, not hardware readiness, private CI or real-run evidence.
HOST-AGENT still owns sampling and its service or Run key, WSL2, GPU support, privacy, idempotence, drift, CPU budget;
this watchdog task is not that service. HOST-SAMPLES-API owns token ingest, server clock/staleness,
rollups/retention/migrations. Bootstrap depends on neither and adds no sampler.
For catalog/routing/MCP details see [`docs/SPAWNER.md`](../docs/SPAWNER.md).

### Default Omnigraph connection

After watchdog installation both bootstraps run the same fail-soft Omnigraph helper:
read site config, cache the client pinned only in `.mcp.json` with `npm cache add`,
install session environment, then verify `/healthz` using a bearer header.
Copy `site.env.example` outside the repository to `~/.config/plangraph/site.env`
(Windows: `%USERPROFILE%\.config\plangraph\site.env`), or select it with
`PLANGRAPH_SITE_ENV`. Supply `OMNIGRAPH_BASE_URL` and `OMNIGRAPH_TOKEN_FILE`;
the latter names an owner-only file containing one token line. Never commit either.
On Windows remove inherited grants to other accounts from that file's ACL.
Missing/private-file problems print `OPERATOR:` instructions without values.
Linux installs a mode-0600 profile, sourced once by `.profile` and existing
`.zshenv`; tokens are reread at shell start with permissions checked again.
Windows stores both values in the user environment. Start a new session
after setup (Windows applications may require sign-out to refresh environment).
Unchanged files and cached pins are skipped on rerun; verification still runs.
Dry-run prints the Omnigraph plan and skips the configuration helper and copy timer installer.
No npm/curl diagnostics or private values are printed. A failed health check
reports only its status; an unconfirmed path is skipped without another request.

On Linux, applying bootstrap also calls `plangraph bootstrap-memory-copy` with
the checkout. On a host with `og-memory.env`, the Rust command installs the
outage-copy timer through the deploy manifest.
See [outage copy](../docs/og-memory-contract.md#read-only-outage-copy).
