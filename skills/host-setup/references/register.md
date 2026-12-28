# Registering the host, testing it, taking it out

## Contents

R1 host card, R2 tokens, R3 registry files, R4 config files, R5 probes, R6 test runs,
R7 what happens when the host disappears, R8 taking it out.

Who runs a step: **host** = the session on the new computer; **controller** = the attended
session on the controller; **router** = the portfolio router session; **operator** = the owner.
All of R1 to R8 is NOT AUTOMATED YET except where a command does it.

## R1 host card (host writes it, controller reads it)

The host reads its hardware with commands and sends it with the registration. Nobody asks the
owner for cores, memory, drives, GPU or laptop.

```sh
echo "id=$HOST_ID os=linux cores=$(nproc) mem_mb=$(free -m | awk '/^Mem:/{print $2}')"
df -BG --output=avail,target "$WORK_ROOT" | tail -1
df -BG -x tmpfs -x devtmpfs -x squashfs -x overlay --output=avail,target,fstype | sort -rn
{ command -v nvidia-smi >/dev/null && nvidia-smi -L; [ -e /dev/dxg ] && echo "gpu: wsl passthrough"; } | head -1
tailscale ip -4   # on Windows, in PowerShell: & "$env:ProgramFiles\Tailscale\tailscale.exe" ip -4
```

On Windows also read, in PowerShell: laptop = `[bool](Get-CimInstance Win32_Battery)`
(`True` on a laptop); drives = the list of windows.md W3b; GPU =
`(Get-CimInstance Win32_VideoController).Name`. Expected: one line per GPU, an empty result for
none. Put what you read into the host profile `[traits]` (keys `arch`, `cpus`, `ram_gb`, `gpu`, `net`, `low_power`;
`low_power = true` on a laptop) and run the L8 install command again.

Under WSL send two free figures for the work disk, never one for the other: that of the work file system inside Ubuntu
(the first `df` above: room below the disk file's size limit) and that of the Windows drive that holds that file, which
is the space that counts (`df -BG --output=avail,source,target /mnt/<letter>`; it counts only when the source is
`<LETTER>:\` and the target `/mnt/<letter>`, else the drive is not mounted and the folder shows Ubuntu's own space). A full
file system on a free drive and a full drive under a file system that still
shows room both stop work. A figure you cannot read is `unknown`, never a number.

Send to the controller: id, class, OS, cores, memory, drives with free space, GPU, laptop or not,
roles, caps, ssh target, WSL distribution. No secret. On a shared machine reached over Ubuntu
(windows.md, Shared machine) the host card has `ssh_target` = `<fleet-user>@<tailnet address of the
distribution>` (`tailscale ip -4` inside Ubuntu) and no WSL distribution.

- `class`: `restricted` for a borrowed machine or one its owner also uses (the registry then
  enforces at most 4 runs, 2 writers, 2 seats, 5 sessions, and a memory floor of at least
  6144 MB); otherwise `worker`.
- `caps`: writers about one per 8 GB of WSL memory.
- `roles`: `implement`, `review`, `research`; leave out `orchestrate` and `session`.

## R2 tokens (router; values never on a screen)

Two principals: `host-<id>` (role `reader`, used by host-sync `whoami`) and `<id>-spawnd`
(role `spawner`, project `plangraph`). The router pastes this on the keeper host; each value goes
through a pipe into a new 0600 file on the new host. An existing token file is kept only when it
authenticates as that principal with that role. The account that runs this block must have
recorded the new host's key itself and have its own public key accepted there (windows.md W6).
The reuse, resume and count checks were not tried on a new host:

```sh
cd '<controller-checkout>'
# WSL host, through Windows SSH:
on_host() { ssh -T -o BatchMode=yes <windows-ssh> wsl -d Ubuntu-24.04 --exec "$@"; }
# native Linux host, also a WSL host reached over Ubuntu (no Windows hop, R1): on_host() { ssh -T -o BatchMode=yes <fleet-user>@<address> "$@"; }
dir=/home/<fleet-user>/.config/plangraph
keeper='<keeper-url>'
is_principal() {  # token-file name role projects: authenticates on the new host, prints no token
  who=$(on_host env PYTHONPATH=/home/<fleet-user>/code/plangraph/src PG_URL=$keeper PG_TOKEN_FILE=$1 \
    /usr/bin/python3 -m plangraph.keeper.cli whoami </dev/null) || return 1
  case $who in "$2 | role $3 | projects ${4:--} |"*) ;; *) return 1 ;; esac
}
mint() {  # name role projects
  f=$dir/$1.token
  on_host install -d -m 700 $dir </dev/null && have=$(on_host find $dir -maxdepth 1 -size +0 </dev/null) ||
    { echo "FAIL $1: the host gave no file list, nothing changed"; return 1; }
  if printf '%s\n' "$have" | grep -qxF "$f"; then
    is_principal $f $1 $2 "$3" && { echo "KEEP $1: the token authenticates"; return 0; }
    echo "FAIL $1: the existing file does not authenticate as $1, role $2, projects ${3:--}"; return 1
  fi
  if printf '%s\n' "$have" | grep -qxF "$f.new"; then  # left by a broken link: never overwritten
    is_principal $f.new $1 $2 "$3" && on_host mv $f.new $f </dev/null && { echo "OK $1: resumed"; return 0; }
    echo "FAIL $1: $f.new kept, not verified: run again, or mint under a new name"; return 1
  fi
  on_host install -m 600 /dev/null $f.new </dev/null || return 1
  if ( set -o pipefail
       PYTHONPATH=src python3 -m plangraph.keeper.cli --config <keeper-config> \
         admin add-principal "$1" --role "$2" --projects "$3" |
         sed -n "s/^$1 token (shown once): //p" | on_host dd of=$f.new status=none ) &&
     [ "$(on_host wc -w $f.new </dev/null | cut -d' ' -f1)" = 1 ] &&  # exactly one token
     is_principal $f.new $1 $2 "$3" && on_host mv $f.new $f </dev/null  # publish only what authenticates
  then echo "OK $1"; else echo "FAIL $1: see the message above; a non-empty $f.new is kept"; return 1; fi
}
mint host-<id> reader ""
mint <id>-spawnd spawner plangraph
```

If the keeper says the principal already exists, or a value was minted and not stored, mint
under a new name and put that name in `site.toml` or `plangraph.env`; then `admin revoke <old>`
with the same `--config`. Rotate the same way: new name, point the files at it, verify, revoke.
Do not use `plangraph keeper ... token --host`: it mints an ingest-only telemetry token.
Gateway key (`omniroute-client.key`) and `omniroute-base-url`: router or operator places them,
mode 0600. Never copy a token file from another host.

Proof (host): `plangraph keeper --as host-<id> whoami` prints `host-<id> | role reader | projects - |` as whole fields.

## R3 registry files

Fields: `docs/schemas/hosts.schema.json`, example `docs/schemas/examples/hosts.example.json`.
The optional `serves` limits what the computer's spawner is held to ([readiness](../../../deploy/systemd/README.md));
add it only once every computer that reads that registry runs a release that knows the field.
The registry is per host and not in the repository. Two files change; one that exists is backed up and changed in place,
and an entry with this id is changed, never added twice:

1. **Controller** (`~/.config/plangraph/hosts.json`): back it up, add the entry below.
2. **New host**: its own file `{"version": 1, "self": "<id>", "hosts": [<the same entry>]}`, where
   the entry has `"transport": "local"` and neither `ssh_target` nor `wsl_distro` (validation
   refuses `wsl_distro` on a local entry).

Other hosts need the entry only if they place work on the new host. Nobody edits `ps-hosts.json`
or `overflow-hosts.json` by hand: `plangraph genconfig write --registry` derives both.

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
    "PLANGRAPH_WORKTREE_MOUNTS": "<work-root>",
    "PLANGRAPH_WORK_MOUNTS": "<work-root>"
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

Leave `wsl_distro` out of the controller entry on native Linux and on a WSL host reached over Ubuntu. `<work-root>` must be a filesystem of its own, not `/`
or a folder on it (linux.md L4).
`remote_placement` stays `false` until R5 passes. Run this right after adding the closed entry,
before any R5 probe (they read `ps-hosts.json`), on the controller and the new host:

```sh
plangraph genconfig write --registry ~/.config/plangraph/hosts.json
plangraph genconfig check --registry ~/.config/plangraph/hosts.json
```

If the fleet launch policy lists hosts, a spawn that names the new host needs a
`host_exceptions` row there with `host`, `decision` (a `D-<n>` id) and `until` (`YYYY-MM-DD`);
the router records it (docs/operations/spawner-remote-placement.md). A policy host entry alone
does not permit it.
The new host gets its copy with `plangraph host-sync --install-host-policy <source-file>`.

The controller needs no restart for a registry change: `pg-spawnd` reads `hosts.json` when it
admits work and `pg-spawnd serve` keeps no copy; the liveness timer reads it every minute; the
keeper does not read it for this. Read from the code, not tried with a new host. If the id does
not show up, restart once: `systemctl --user restart pg-spawnd-serve.service`.

## R4 files on the new host

Set each line once; change one that is there.
`plangraph.env`: `PG_URL=<keeper-url>`, `PG_TOKEN_FILE=<home>/.config/plangraph/<id>-spawnd.token`,
`PLANGRAPH_HOST_NAME=<id>`. The mount variables come from the host profile (linux.md L8); do not
write them here by hand, a hand line overrides the profile. `host-roles`: `worker`, under WSL
`worker wsl`.
`host-sync.json`: see linux.md L7; `whoami` =
`["plangraph","keeper","--as","host-<id>","whoami"]`, `spawn` =
`["env","PYTHONPATH=<home>/code/plangraph/src","/usr/bin/python3","-m","plangraph.spawner.cli","spawn","--dry-run"]`.
Write no `SCCACHE_DIR` by hand either: the host profile writes it, and a hand line wins
over it.

## R5 readiness probes

On the new host. First `codex login status` must succeed inside Ubuntu (linux.md L10):

```sh
cd ~/code/plangraph
pg-host-readiness --project . --registry ~/.config/plangraph/hosts.json --state ~/.local/state/plangraph
```

`READY` passes; `MISSING <reason>` names the fix (login, trust, sandbox, disk). If
`pg-host-readiness` is not on PATH, build and install it (release install does not):
`export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/plangraph/cargo-target}"`, then
`cargo build --locked --release --manifest-path rust/Cargo.toml -p pg-worker-core --bin pg-host-readiness`
and only when it built `install -m 0755 "$CARGO_TARGET_DIR/release/pg-host-readiness" ~/.local/bin/`.

On the worker or WSL host, confirm `host-ready-self.timer` is active and
`systemctl --user start host-ready-self.service` succeeds with a newer local `checked_at`.

On the controller:

```sh
cd ~/code/plangraph
PYTHONPATH=src python3 -m plangraph.spawner.host_ready --host <id> --json
```

Also on the controller: `pg-spawnd worker-liveness` (the new id with `"ssh": true`) and
`pg-spawnd host check-spawn-host <id>` (prints `null` when the fleet policy lets it be named).
`systemctl --user is-active host-ready.timer` must print `active`: it is deployed to the `keeper`
role only. On another controller install it before opening placement, else the record expires:
follow docs/host-tools.md line 494 (copy the files of `deploy/host-ready/` to
`~/.config/systemd/user/`, `systemctl --user daemon-reload`,
`systemctl --user enable --now host-ready.timer`).

Also before opening placement, on the new host the build-target probe must return
`.mount` = `<work-root>` and `.primary` = `<work-root>/plangraph/cargo-target`:
`(set -a; . ~/.config/plangraph/host-profile.env; set +a; pg-spawnd host build-target)`.

`"ok": true` passes; each failure prints `HOST-NOT-READY <id> <check> <reason>`. The check
covers checkout, main SHA, tools, logins, memory and disk. Then set `remote_placement: true` in
both `hosts.json` files, the controller's and the new host's own, and run `genconfig write` and
`check` again on each. The `host-ready.timer` on the controller refreshes the record; a record older
than ten minutes does not admit work.

## R6 first test run (controller)

A dry run, then one small real research run. Card format: `skills/plangraph-spawn/SKILL.md`; the
card has no `cwd`. The Python `spawn` has no host option, so the run is steered by a second,
small registry: the spawner reads `$XDG_CONFIG_HOME/plangraph/hosts.json`. The live `hosts.json`
is not changed.

First write `<registry-file>` by hand, outside the config folder, with two entries only:

- `version` 1, `self` as in the live file, `public_repos` `["plangraph"]`;
- the live file's own (`self`) entry, with `roles` set to `["orchestrate"]`, so it places work
  elsewhere first;
- the new host's controller entry (R3), with `remote_placement: true`.

Then run the block as a whole. It works in a subshell on a temporary config folder that links
everything else and is removed on every exit, so your own shell keeps the live registry. The
checkout is the one that the `self` entry names under `repos.plangraph`:

```sh
(
set -eu
root=${XDG_CONFIG_HOME:-$HOME/.config}
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT   # removes the links, not their targets
mkdir "$t/plangraph"
for f in "$root"/*; do [ "${f##*/}" = plangraph ] || ln -s "$f" "$t/"; done
for f in "$root"/plangraph/*; do
  case ${f##*/} in hosts.json*|ps-hosts.json|overflow-hosts.json) ;; *) ln -s "$f" "$t/plangraph/" ;; esac
done
cp '<registry-file>' "$t/plangraph/hosts.json"
export XDG_CONFIG_HOME="$t"
cd ~/code/plangraph
plangraph genconfig write --directory "$t/plangraph" --registry "$t/plangraph/hosts.json"
PYTHONPATH=src python3 -m plangraph.spawner.cli spawn --card @<card.json> --role research --dry-run "health"
PYTHONPATH=src python3 -m plangraph.spawner.cli spawn --card @<card.json> --role research --wait 600 "List the files in docs/schemas. Change nothing."
)
```

Proof: the receipt shows `status: completed` and `host: <id>`. Any other host is a failed test:
the controller takes the run itself only when the new host refuses, and the record says why.
If the wait times out, read the run later with `plangraph-spawn wait <RUN_ID>`. Read from the
code, not tried.

## R7 when the host disappears in the middle of a run

What happens today:

- The controller's `pg-worker-liveness.timer` (`pg-spawnd worker-liveness --deliver`, once a
  minute) probes SSH. The first missed probe blocks new placement on the host and raises an
  alert to routing that lists the affected run IDs. The first good probe clears the block at
  once; there is no extra hold after a long absence.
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
   `pg-` timers and `pg-spawnd-serve.service`; under WSL also
   `sudo systemctl disable --now pg-wsl-cache-guard.timer`, a system unit. Done when
   `systemctl --user list-units --state=active 'plangraph*' 'pg*'` lists none and, under WSL, `systemctl is-active
   pg-wsl-cache-guard.timer` prints `inactive`.
3. Controller: back up `hosts.json`, remove the entry, `genconfig write` and `check`.
4. Router, on the keeper host: `PYTHONPATH=src python3 -m plangraph.keeper.cli --config
   <keeper-config> admin revoke host-<id>`, the same for `<id>-spawnd`; rotate any gateway key.
5. Operator: remove the machine from the tailnet; delete the SSH key line, the scheduled tasks and
   the firewall rules of windows.md.
