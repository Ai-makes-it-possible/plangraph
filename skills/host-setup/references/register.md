# Registering the host, testing it, taking it out

## Contents

R1 host card, R2 tokens, R3 registry files, R4 config files, R5 probes, R6 test runs,
R7 what happens when the host disappears, R8 taking it out.

Who runs a step: **host** = the session on the new computer; **controller** = the attended
session on the controller; **router** = the portfolio router session; **operator** = the owner.
All of R1 to R8 is NOT AUTOMATED YET except where a command does it.

## R1 host card (host writes it, controller reads it)

```sh
echo "id=$HOST_ID os=linux cores=$(nproc) mem_mb=$(free -m | awk '/^Mem:/{print $2}')"
df -BG --output=avail "$WORK_ROOT" | tail -1
tailscale ip -4   # on Windows: run in PowerShell
```

Send to the controller: id, class, OS, cores, memory, free disk, roles, caps, ssh target,
WSL distribution. No secret.

- `class`: `restricted` for a borrowed machine or one its owner also uses (the registry then
  enforces at most 4 runs, 2 writers, 2 seats, 5 sessions, and a memory floor of at least
  6144 MB); otherwise `worker`.
- `caps`: writers about one per 8 GB of WSL memory.
- `roles`: `implement`, `review`, `research`; leave out `orchestrate` and `session`.

## R2 tokens (router; values never on a screen)

Two principals: `host-<id>` (role `reader`, used by host-sync `whoami`) and `<id>-spawnd`
(role `spawner`, project `plangraph`). The router runs this on the keeper host; the value goes
through a pipe straight into a 0600 file on the new host:

```sh
cd <controller-checkout>
mint() {  # name role projects
  PYTHONPATH=src python3 -m plangraph.keeper.cli --config <keeper-config> \
    admin add-principal "$1" --role "$2" --projects "$3" |
  ssh <new-host-route> "umask 077; mkdir -p ~/.config/plangraph; sed -n 's/^$1 token (shown once): //p' > ~/.config/plangraph/$1.token; test -s ~/.config/plangraph/$1.token"
}
mint host-<id> reader ""
mint <id>-spawnd spawner plangraph
```

For a WSL host `<new-host-route>` is `<windows-ssh> wsl -d <distro> -- bash -c` with the remote
command quoted once more. A nonzero exit means the token is lost: run
`admin revoke <name>` with the same `--config` and mint under a new name.
Gateway key (`omniroute-client.key`) and `omniroute-base-url`: router or operator places them,
mode 0600. Never copy a token file from another host.

Proof (host): `plangraph keeper --as host-<id> whoami` prints `host-<id> | role reader`.

## R3 registry files

Fields: `docs/schemas/hosts.schema.json`, example `docs/schemas/examples/hosts.example.json`.
The registry is per host and not in the repository. Two files change:

1. **Controller** (`~/.config/plangraph/hosts.json`): back it up, add the entry below.
2. **New host**: the same entry, `"self": "<id>"`, `"transport": "local"`, no `ssh_target`.

Other hosts need the entry only if they place work on the new host.

```json
{
  "id": "<id>", "class": "restricted", "aliases": [],
  "transport": "ssh", "ssh_target": "<user>@<address>", "wsl_distro": "Ubuntu-24.04",
  "os": "linux", "remote_placement": false,
  "state_dir": "<home>/.local/state/plangraph",
  "env": {
    "PATH": "<home>/.local/bin:<home>/.cargo/bin:<home>/.opencode/bin:/usr/bin:/bin",
    "PG_HOST_ROLES": "worker",
    "PLANGRAPH_BUILD_MOUNTS": "<work-root>",
    "PLANGRAPH_WORKTREE_MOUNTS": "<work-root>"
  },
  "caps": {"max_runs": 4, "max_writers": 2, "max_seats": 2, "max_sessions": 4, "mem_floor_mb": 6144},
  "warmup": {"warmup_s": 30, "ramp_mb": {"implement": 2048, "review": 1024, "research": 512}},
  "session_mb": 2048,
  "roles": ["implement", "review", "research"],
  "repos": {"plangraph": {
    "root": "<home>/code/plangraph",
    "worktrees_root": "<work-root>/plangraph/worktrees",
    "remote": "https://github.com/<owner>/plangraph.git",
    "python": "<home>/code/plangraph/.venv/bin/python",
    "import_roots": ["rust", "docs"],
    "cache_env": {"PG_CACHE": "<work-root>/plangraph/cache/%SLOT%"}
  }}
}
```

Leave `wsl_distro` out on native Linux. `<work-root>` must be a mounted filesystem.
`remote_placement` stays `false` until R5 passes. Then (controller, and the new host):

```sh
plangraph genconfig write --registry ~/.config/plangraph/hosts.json
plangraph genconfig check --registry ~/.config/plangraph/hosts.json
```

If the fleet launch policy lists hosts, an explicit launch on the new host also needs a
`host_exceptions` row or a policy entry (router; docs/operations/spawner-remote-placement.md).
The new host gets its copy with `plangraph host-sync --install-host-policy <source-file>`.

## R4 files on the new host

`plangraph.env`: `PG_URL=<keeper-url>`, `PG_TOKEN_FILE=<home>/.config/plangraph/<id>-spawnd.token`,
`PLANGRAPH_HOST_NAME=<id>`, the two mount variables. `host-roles`: `worker`.
`host-sync.json`: see linux.md L7; `whoami` =
`["plangraph","keeper","--as","host-<id>","whoami"]`, `spawn` =
`["env","PYTHONPATH=<home>/code/plangraph/src","/usr/bin/python3","-m","plangraph.spawner.cli","spawn","--dry-run"]`.
For sccache, `SCCACHE_DIR=<work-root>/plangraph/sccache` in `plangraph.env`.

## R5 readiness probes

On the new host:

```sh
cd ~/code/plangraph
pg-host-readiness --project "$PWD" --registry ~/.config/plangraph/hosts.json --state ~/.local/state/plangraph
```

`READY` passes; `MISSING <reason>` names the fix (login, trust, sandbox, disk). If
`pg-host-readiness` is not on PATH, build and install it (release install does not):
`cargo build --locked --release --manifest-path rust/Cargo.toml -p pg-worker-core --bin pg-host-readiness`
then `install -m 0755 "$CARGO_TARGET_DIR/release/pg-host-readiness" ~/.local/bin/`.

On the controller:

```sh
cd ~/code/plangraph
PYTHONPATH=src python3 -m plangraph.spawner.host_ready --host <id> --json
```

`"ok": true` passes; each failure prints `HOST-NOT-READY <id> <check> <reason>`. The check
covers checkout, main SHA, tools, logins, memory and disk. Then set `remote_placement: true`
on the controller and run `genconfig write` again. The `host-ready.timer` there refreshes the
record; a record older than ten minutes does not admit work.

## R6 first test run (controller)

A dry run, then one small real research run. Card format: `skills/plangraph-spawn/SKILL.md`.

```sh
cd ~/code/plangraph
PYTHONPATH=src python3 -m plangraph.spawner.cli route --card @<card.json> --role research
PYTHONPATH=src python3 -m plangraph.spawner.cli spawn --card @<card.json> --role research --dry-run "health"
PYTHONPATH=src python3 -m plangraph.spawner.cli spawn --card @<card.json> --role research "List the files in docs/schemas. Change nothing."
plangraph-spawn wait <RUN_ID> --timeout 600
plangraph-spawn ps --all-hosts
```

Proof: the run record names `<id>` as host. Placement picks the host with the most free
memory, so a run may land elsewhere; to force this host, name it in the request (needs the
policy exception of R3). Forcing flags: see `spawn --help` in the checkout.

## R7 when the host disappears in the middle of a run

What happens today:

- The controller's `pg-worker-liveness.timer` (`pg-spawnd worker-liveness --deliver`, once a
  minute) probes SSH. The first missed probe blocks new placement on the host and raises an
  alert to routing that lists the affected run IDs. A successful probe clears the block.
- A running run is **not** moved or restarted elsewhere. Its record stays `running` or
  `unknown`. If only the link dropped, the run goes on and its result is read later.
- If the machine was switched off or WSL stopped, the run process is gone. Work that was not
  committed and fetched stays on that disk until the host returns. Someone must start the item
  again by hand; treat two writers on one item as possible if the host comes back.
- A claim in the keeper is freed only when its lease expires or someone releases it.

Before switching off on purpose (controller): `pg-spawnd worker-maintenance <id> <end-unix-seconds>`
stops new placement at once, then wait until `plangraph-spawn ps --all-hosts --active` shows
no run on the host. This does not stop running work.

## R8 taking a host out

1. Controller: `pg-spawnd worker-maintenance <id> <far-future-seconds>`; wait for its runs to end.
2. Host: push or fetch any unmerged work; `systemctl --user disable --now` the plangraph and
   `pg-` timers and `pg-spawnd-serve.service`.
3. Controller: back up `hosts.json`, remove the entry, `genconfig write` and `check`.
4. Router: `admin revoke host-<id>` and `admin revoke <id>-spawnd`; rotate any gateway key.
5. Operator: remove the machine from the tailnet; delete the SSH key line and the scheduled task.
