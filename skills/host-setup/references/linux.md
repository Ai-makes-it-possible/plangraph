# Linux part (Ubuntu 26.04 or 24.04, native or inside WSL2)

## Contents

L1 packages, L1b network and SSH (native Ubuntu or WSL), L2 toolchains, L3 agent CLIs, L4 GitHub,
repositories and work disk, L5 build, L6 Python, L7 configuration, L8 release and units, L9 git identity and hooks, L10 logins (under WSL too, before readiness). Test record at the end.

Blocks marked `bash` need no logins and no systemd. Blocks marked `sh` need a login, systemd, a token or a second
host. Run as the fleet user, a normal user with sudo. Every block can be repeated.

Set these first in every shell (values come from the operator or the controller session):

```sh
export REPO_SLUG='<owner>/plangraph'      # public code repository
export DATA_SLUG='<owner>/<data-repo>'    # private router data repository
export HOST_ID='<host-id>'                # lowercase, letters digits hyphens
export WORK_ROOT='<work-root>'            # own filesystem (L4); loop image: /mnt/plangraph-work
```

## L1 packages

Check: `command -v git gh jq rg clang cc bwrap pkg-config unzip curl xz ssh` prints twelve lines and
`dpkg -s libssl-dev python3-dev python3-venv >/dev/null` exits 0. Then skip.

```bash
export DEBIAN_FRONTEND=noninteractive
sudo apt-get update -q
sudo apt-get install -y -q git gh jq curl ca-certificates build-essential clang pkg-config \
  libssl-dev unzip xz-utils python3 python3-dev python3-venv ripgrep bubblewrap openssh-client
git --version && gh --version && rg --version
```

Fails: a held `dpkg` lock means unattended upgrades run; wait. Docker is optional: use an installed one, never install it.

## L1b network and SSH (native Ubuntu, or inside WSL in place of windows.md W4 and W6)

Check: `tailscale status` shows the controller; `systemctl is-enabled ssh.service` prints `enabled`;
`systemctl is-active ssh.service ssh.socket` prints `active`, then `inactive`; `systemctl show ssh.service -p Restart
-p RestartUSec -p StartLimitIntervalUSec -p RestartPreventExitStatus` prints `Restart=on-failure`, `RestartUSec=5s`,
`StartLimitIntervalUSec=0` (no start limit) and an empty `RestartPreventExitStatus=`; `sudo sshd -T` prints
`permitrootlogin no`, `allowusers <fleet-user>`, `listenaddress <tailnet address>:22`; `sudo ss -tlnH 'sport = :22'` lists
that address only; `sudo ufw status` shows `Status: active` and `22/tcp on tailscale0`; the password login at the end of
this section is refused. Tailscale first, if no controller shows (operator signs in):

```sh
command -v tailscale >/dev/null || curl -fsSL https://tailscale.com/install.sh | sh
sudo systemctl enable --now tailscaled
sudo tailscale up     # signs in or reconnects; without flags, so settings made earlier stay
sudo tailscale set --hostname "${HOST_ID:?}"
tailscale ip -4
```

Then SSH (operator's OK: firewall change). Firewall and key-only login come before the server, and a fresh install is
masked until the checks pass. `ufw` denies all other incoming connections too. The block stops at the first error:

```sh
(
set -eu
key='<controller-public-key>'; cn='<controller-name>'; ca='<controller-address>'
case "$key" in ssh-*|ecdsa-*) ;; *) echo "set key to the controller's public key line" >&2; exit 1 ;; esac
case "$cn $ca" in *'<'*) echo "set cn and ca to the controller's name and tailnet address" >&2; exit 1 ;; esac
sudo apt-get install -y -q ufw
sudo ufw allow in on tailscale0 to any port 22 proto tcp
sudo ufw --force enable
install -d -m 0700 "$HOME/.ssh"
f="$HOME/.ssh/authorized_keys"; [ -z "$(tail -c1 "$f" 2>/dev/null)" ] || echo >> "$f"   # end the last line
grep -qxsF "$key" "$f" || printf '%s\n' "$key" >> "$f"
chmod 600 "$f"
sudo mkdir -p /etc/ssh/sshd_config.d /etc/systemd/system/ssh.service.d
ts=$(tailscale ip -4 | head -1); [ -n "$ts" ] || { echo "tailscale has no address" >&2; exit 1; }
printf 'PubkeyAuthentication yes\nPasswordAuthentication no\nPermitRootLogin no\nMaxStartups 60:30:120\nLoginGraceTime 30\nKbdInteractiveAuthentication no\nAuthenticationMethods publickey\nAllowUsers %s\nListenAddress %s\n' "$USER" "$ts" |
  sudo tee /etc/ssh/sshd_config.d/00-plangraph.conf >/dev/null
printf '[Unit]\nAfter=tailscaled.service\nStartLimitIntervalSec=0\n[Service]\nRestart=on-failure\nRestartSec=5\nRestartPreventExitStatus=\n' | sudo tee /etc/systemd/system/ssh.service.d/10-tailscale.conf >/dev/null
dpkg -s openssh-server >/dev/null 2>&1 || sudo systemctl mask ssh.service ssh.socket
sudo apt-get install -y -q openssh-server
sudo install -d -m 0755 /run/sshd
sudo sshd -t
eff=$(sudo sshd -T -C "user=$USER,host=$cn,addr=$ca,laddr=$ts,lport=22")   # as for the controller's login, Match applied
[ "$(printf '%s\n' "$eff" | grep -cxE 'passwordauthentication no|kbdinteractiveauthentication no|authenticationmethods publickey')" = 3 ] ||
  { echo "this connection allows other logins: fix it, sshd was not (re)started" >&2; exit 1; }
sudo systemctl unmask ssh.service ssh.socket
sudo systemctl daemon-reload
sudo systemctl disable --now ssh.socket || true
sudo systemctl disable ssh.service   # enabled only after the password login from the controller is refused
sudo systemctl restart ssh.service
on=$(sudo ss -tlnH 'sport = :22' | awk '{print $4}')   # what listens now, not what the files say
[ "$on" = "$ts:22" ] || { sudo systemctl stop ssh.service; echo "port 22 listens on ${on:-nothing}, wanted only $ts:22" >&2; exit 1; }
ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
)
```

The controller records this host key as in windows.md W6, then `ssh -o BatchMode=yes <fleet-user>@<address> true` passes
and a password login is refused: `ssh -o BatchMode=yes -o PubkeyAuthentication=no -o PreferredAuthentications=password,keyboard-interactive
<fleet-user>@<address> true` must print `Permission denied (publickey).` Then `sudo systemctl enable ssh.service`; else
`sudo systemctl disable --now ssh.service ssh.socket` and report. With Tailscale on Windows too, apply windows.md W6b.

## L2 toolchains

Check: `rustc +1.100.0 --version; cargo +stable --version; node --version; uv --version; protoc --version`. Skip only when
all five print, node as `v22` and protoc as `29.3`. The Rust pin is `rust-toolchain.toml`; keep the number below equal to its `channel`.

```bash
mkdir -p "$HOME/.local/bin"
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
grep -qs 'plangraph-path' "$HOME/.profile" || \
  echo 'export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH" # plangraph-path' >> "$HOME/.profile"
command -v rustup >/dev/null || curl -fsSL https://sh.rustup.rs | sh -s -- -y --default-toolchain none --profile minimal
rustup toolchain install 1.100.0 --profile minimal -c rustfmt -c clippy
rustup default 1.100.0
rustup toolchain install stable --profile minimal
cargo +stable --version   # readiness checks the pin and stable
command -v uv >/dev/null || curl -fsSL https://astral.sh/uv/install.sh | sh
```

Node 22 (official tarball, checksum verified) and protoc 29.3 (the distribution package is older than the fleet uses):

```bash
if ! node --version 2>/dev/null | grep -q '^v22\.'; then
  d=$(mktemp -d)
  base=https://nodejs.org/dist/latest-v22.x
  curl -fsSL "$base/SHASUMS256.txt" -o "$d/sums"
  f=$(awk '/linux-x64.tar.xz$/{print $2}' "$d/sums")
  curl -fsSL "$base/$f" -o "$d/$f"
  (cd "$d" && grep " $f\$" sums | sha256sum -c -) &&   # a wrong checksum unpacks nothing
  mkdir -p "$HOME/.local/node" &&
  tar -xJf "$d/$f" -C "$HOME/.local/node" --strip-components=1 &&
  for b in node npm npx; do ln -sfn "$HOME/.local/node/bin/$b" "$HOME/.local/bin/$b"; done
  rm -rf "$d"
fi
if ! protoc --version 2>/dev/null | grep -q '29\.3'; then
  d=$(mktemp -d)
  curl -fsSL https://github.com/protocolbuffers/protobuf/releases/download/v29.3/protoc-29.3-linux-x86_64.zip -o "$d/p.zip"
  unzip -oq "$d/p.zip" 'bin/*' 'include/*' -d "$HOME/.local"
  rm -rf "$d"
fi
node --version | grep '^v22\.' && protoc --version | grep '29\.3'   # fails unless both are there
```

## L3 agent CLIs

Check: `claude --version; codex --version; opencode --version; agy --version`.

```bash
command -v claude >/dev/null || curl -fsSL https://claude.ai/install.sh | bash
command -v codex >/dev/null || npm install -g --prefix "$HOME/.local" @openai/codex@0.177.4
command -v opencode >/dev/null || [ -x "$HOME/.opencode/bin/opencode" ] || curl -fsSL https://opencode.ai/install | bash
grep -qs '\.opencode/bin' "$HOME/.profile" || \
  echo 'export PATH="$HOME/.opencode/bin:$PATH" # plangraph-opencode' >> "$HOME/.profile"
export PATH="$HOME/.opencode/bin:$PATH"
claude --version && codex --version && opencode --version
```

Readiness needs Codex to trust the checkout and to skip its update prompt. The block writes
`~/.codex/config.toml` only when there is none (never print this file):

```bash
(
umask 077; mkdir -p "$HOME/.codex"; f="$HOME/.codex/config.toml"
if [ -e "$f" ]; then
  echo "config.toml exists: edit it by hand"
else
  printf 'check_for_update_on_startup = false\n\n[projects."%s/code/plangraph"]\ntrust_level = "trusted"\n' "$HOME" > "$f"
fi
)
```

When the file exists, run the check block below first: `codex config ok` means nothing to do. Else make a new backup:
`f=$(readlink -f ~/.codex/config.toml); b=$(mktemp "$f.bak.XXXXXX") && cat "$f" > "$b"`. Edit a copy next to `$f`,
validate it (`CONFIG` set to it), write it back with `cat <copy> > "$f"` (links, owner and mode stay; `$b` has the old
content if the disk is full), then delete the copy. Change only the top-level `check_for_update_on_startup = false` and
`trust_level = "trusted"` under `[projects."<home>/code/plangraph"]`; search for those names, print no other content.

```bash
CONFIG="${CONFIG:-$HOME/.codex/config.toml}" python3 - <<'PY' 2>/dev/null && echo "codex config ok" || { echo "codex config NOT ok" >&2; false; }
import os, tomllib
home = os.path.expanduser("~")
with open(os.environ["CONFIG"], "rb") as f:
    c = tomllib.load(f)
assert c["check_for_update_on_startup"] is False
assert c["projects"][home + "/code/plangraph"]["trust_level"] == "trusted"
PY
```

`agy` (Antigravity CLI): NOT AUTOMATED YET, no installer is recorded in this repository. Follow the vendor's CLI page
(https://antigravity.google/docs/cli/reference/), then check `agy --version`. `muse` (the release warns without it) and
`herdr` (only for interactive fleet sessions) are NOT AUTOMATED YET. Fails: an npm permission error means no `--prefix`.

## L4 GitHub, repositories and work disk

Check: `gh auth status` passes, `git -C ~/code/plangraph rev-parse --short HEAD` prints, `~/code/<data-repo>/.git`
is there, `mountpoint -q "$WORK_ROOT"` passes, `stat -c %d "$WORK_ROOT" "$(dirname "$WORK_ROOT")"` differs, and
`test -w "$WORK_ROOT"` and `test -w "$WORK_ROOT/plangraph/worktrees"` pass.

```bash
mkdir -p "$HOME/code" "$HOME/code/plangraph-worktrees"
[ -d "$HOME/code/plangraph/.git" ] || git clone "https://github.com/${REPO_SLUG:?}.git" "$HOME/code/plangraph"
git -C "$HOME/code/plangraph" fetch -q origin
git -C "$HOME/code/plangraph" log -1 --oneline
```

GitHub sign-in comes before the private clone (the operator completes the browser step):

```sh
gh auth status || gh auth login --hostname github.com --git-protocol https --web
gh auth setup-git
data="$HOME/code/${DATA_SLUG##*/}"; [ -d "$data/.git" ] || gh repo clone "${DATA_SLUG:?}" "$data"
```

`$WORK_ROOT` must be a mount with its own device number: build admission refuses a folder on `/` and a bind mount
(`work mount is not a separate filesystem`). List the candidates first:
`df -BG -t ext4 -t xfs -t btrfs --output=avail,source,target | sort -rn`. A candidate has at least 40 GB free, another
source than `/`, and is no system mount (`/`, under `/boot`, `/home`, `/var`, `/usr`, `/tmp`). Use the one with the most
free space; with none, or in doubt, take the image. Format nothing that holds a file system without the owner's typed
yes. A machine with one disk gets one sparse ext4 image, sized to leave 20 percent free. Under WSL use windows.md W3b, or
this block (it measures the drive of the distribution; Ubuntu mounts the image with no Windows task). Its drive lookup is
not tested and cannot run over SSH: there set `DISTRO_DRIVE=/mnt/<drive>`.

```sh
(
set -eu
: "${WORK_ROOT:?}"
img=/var/lib/plangraph-work.img
row="$img $WORK_ROOT ext4 loop,discard,nofail 0 2"
stop() { echo "$*: stopping" >&2; exit 1; }
case $WORK_ROOT in /mnt/wsl/*) mountpoint -q "$WORK_ROOT" || stop "$WORK_ROOT not mounted (W3b)" ;; esac
disk=/var/lib; grep -qi microsoft /proc/version && disk=${DISTRO_DRIVE:-/mnt/$(powershell.exe -NoProfile -Command "(Get-ChildItem HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss | ? { \$_.GetValue('DistributionName') -eq '$WSL_DISTRO_NAME' }).GetValue('BasePath')" | tr -d '\r' | sed -E 's/^(\\\\\?\\)?(.):.*/\L\2/')}
if ! mountpoint -q "$WORK_ROOT" || sudo test -e "$img"; then
  if ! sudo test -e "$img"; then
    [ "$disk" = /var/lib ] || [ "$(findmnt -n -o FSTYPE --mountpoint "$disk")" = 9p ] || stop "no Windows drive at $disk, set DISTRO_DRIVE"
    gb=$(df -B1G --output=size,avail "$disk" | awk 'NR==2{print $2-int($1/5)-1}')
    [ "$gb" -ge 40 ] || stop "only $gb GB usable, 40 needed"
    new=$(sudo mktemp "$img.new.XXXXXX")
    sudo truncate -s "${gb}G" "$new"
    sudo mkfs.ext4 -q -F "$new"
    sudo mv -n "$new" "$img"
  fi
  [ "$(sudo stat -c '%F %U %a' "$img")" = "regular file root 600" ] || stop "$img is not a root-owned 0600 file"
  [ "$(sudo blkid -p -s TYPE -o value "$img")" = ext4 ] || stop "$img is not ext4, nothing written"
  have=$(awk -v i="$img" -v m="$WORK_ROOT" '$1 !~ /^#/ && ($1==i || $2==m) {print $1" "$2" "$3" "$4}' /etc/fstab)
  [ -z "$have" ] || have="${have% *} $(printf '%s' "${have##* }" | tr , '\n' | sort | paste -sd,)"   # any option order
  case "$have" in
    "") [ -z "$(tail -c1 /etc/fstab)" ] || echo | sudo tee -a /etc/fstab >/dev/null
        echo "$row" | sudo tee -a /etc/fstab >/dev/null ;;
    "$img $WORK_ROOT ext4 discard,loop,nofail") ;;
    "$img $WORK_ROOT ext4 loop,nofail") echo "add discard to the options of the fstab row: lost after a restart" ;;
    *) stop "conflicting /etc/fstab rows for $img or $WORK_ROOT" ;;
  esac
  sudo mkdir -p "$WORK_ROOT"
  mountpoint -q "$WORK_ROOT" || sudo mount "$WORK_ROOT"
fi
mountpoint -q "$WORK_ROOT" || stop "$WORK_ROOT is not mounted"
[ "$(stat -c %d "$WORK_ROOT")" != "$(stat -c %d "$(dirname "$WORK_ROOT")")" ] || stop "$WORK_ROOT has no own device"
src=$(findmnt -n -o SOURCE "$WORK_ROOT")
if sudo test -e "$img"; then
  [ "$(sudo losetup -n -O BACK-FILE "$src")" = "$img" ] || stop "$WORK_ROOT is mounted from $src, not from $img"
  findmnt -n -o OPTIONS "$WORK_ROOT" | tr , '\n' | grep -qx discard || sudo mount -o remount,discard "$WORK_ROOT"
fi
held=$(sudo ls -A "$WORK_ROOT")   # only a new, empty file system changes its owner
[ -n "$(printf '%s' "$held" | grep -vx 'lost+found')" ] || sudo chown "$USER:" "$WORK_ROOT"
test -w "$WORK_ROOT" || stop "$WORK_ROOT holds files and is not writable: ask the owner before a chown"
for d in "" /worktrees /cache /cargo-target /sccache; do
  d=$WORK_ROOT/plangraph$d
  [ -d "$d" ] || sudo install -d -o "$USER" "$d"   # a folder that is there keeps owner and mode
  test -w "$d" || stop "$d is not writable: ask the owner before a chown"
done
echo "work disk ok"
)
```

## L5 build the binaries

No download of prebuilt binaries exists: every host builds. NOT AUTOMATED YET before `plangraph` exists. Check:
`plangraph --version && pg-spawnd --version && plangraph-spawn --version` runs, `test -x ~/.local/bin/host-sync` and
`plangraph setup check --component sccache` pass. Then skip to L6. One Cargo build at a time; the first one takes many minutes.

```bash
(
set -eu   # a failed build installs nothing
cd "$HOME/code/plangraph"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/plangraph/cargo-target}"
cargo build --locked --release --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph --bin host-sync
cargo build --locked --release --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd --bin plangraph-spawn
for b in plangraph host-sync pg-spawnd plangraph-spawn; do install -m 0755 "$CARGO_TARGET_DIR/release/$b" "$HOME/.local/bin/$b"; done
plangraph --version
plangraph host-sync --check-protoc
)
```

Then the pinned compiler cache:

```bash
plangraph setup apply --component sccache
plangraph setup check --component sccache
```

Fails: out of memory means too many jobs; repeat with `CARGO_BUILD_JOBS=4`.

## L6 Python environment

The spawner and the readiness probe still import the checkout's Python sources.
Check, in `~/code/plangraph`: the last two commands of this block pass, the first naming `pytest-xdist`.

```bash
cd "$HOME/code/plangraph"
[ -x .venv/bin/python ] || uv venv --seed .venv
uv pip install --python .venv/bin/python --require-hashes -r requirements-ci.txt
.venv/bin/python -m pytest -VV 2>&1 | grep pytest-xdist &&
PYTHONPATH=src .venv/bin/python -m plangraph.spawner.cli --help >/dev/null && echo "spawner sources ok"
```

## L7 configuration

Files live in `~/.config/plangraph/`. Never print them. List names with `ls`.

```bash
install -d -m 0700 "$HOME/.config/plangraph" "$HOME/.local/state/plangraph/shared"
plangraph setup apply
plangraph setup check
```

`setup apply` creates `plangraph.env` with a `PG_URL` line: change that line, add no second one.

Hand steps, NOT AUTOMATED YET (mode 0600 each; contents: register.md R2 to R4):

| File | Holds |
|---|---|
| `host-roles` | `worker`; under WSL `worker wsl` |
| `plangraph.env` | `PG_URL`, `PG_TOKEN_FILE`, `PLANGRAPH_HOST_NAME` (L8 adds the mount block) |
| `hosts.json` | this host's registry entry, `self` = host id |
| `site.toml` | from `examples/site.toml.example`: `[keeper] url`, `[keeper.profiles.host-<id>] token_file` |
| `host-sync.json` | `repo`, `github_repo`, `host`, `canary` (= host id), `shared_state` (`<home>/.local/state/plangraph/shared`, absolute; rollout refuses a missing folder), `whoami`, `spawn` |
| `host-sync.env` | `PATH` with `~/.local/bin` and `~/.cargo/bin`, `CARGO_TARGET_DIR` |
| `host-<id>.token`, `<id>-spawnd.token` | written by the router, see register.md |
| `omniroute-base-url`, `omniroute-client.key` | gateway legs; the router or operator places them |

`canary` is this host because `shared_state` is not mounted from another host; a follower would wait forever for a
canary receipt. When the files are in place, `plangraph env check` reports what is still missing.

Every Linux host, also under WSL. Non-interactive SSH meets an early return in Ubuntu's `.bashrc`, so
the `plangraph-ssh` lines go above it; readiness refuses Ubuntu's umask 0002, so `umask 022` is first in
`~/.bashrc` and `~/.profile`. The block moves a complete copy over each file (mode and links stay):

```bash
(
set -eu
umask 022
prepend() {  # file: stdin goes above its content; a link stays, its target is replaced
  t=$(readlink -f "$1"); [ -e "$t" ] || : >> "$t"
  [ "$(stat -c '%h %u' "$t")" = "1 $(id -u)" ] ||   # a rename would break a hard link or change the owner
    { echo "$t has a hard link or another owner: add the lines at its top in place, then run again" >&2; exit 1; }
  new=$(mktemp "$t.XXXXXX"); cp -p "$t" "$new"   # keeps mode, group and ACL
  cat - "$t" > "$new"; mv "$new" "$t"            # one rename: never a half file
}
grep -qs 'plangraph-ssh' "$HOME/.bashrc" || prepend "$HOME/.bashrc" <<'RC'
# plangraph-ssh
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$HOME/.opencode/bin:$PATH"
if [ -r "$HOME/.config/plangraph/plangraph.env" ]; then set -a; . "$HOME/.config/plangraph/plangraph.env"; set +a; fi
RC
for f in "$HOME/.bashrc" "$HOME/.profile"; do
  [ "$(head -n 1 "$f" 2>/dev/null)" = 'umask 022' ] || echo 'umask 022' | prepend "$f"
done; head -n 1 "$HOME/.bashrc" "$HOME/.profile"
)
```

Proof on native Linux and over Ubuntu (L1b), from the controller:
`ssh <route> 'command -v plangraph; umask; echo ${PG_URL:+url} ${PG_TOKEN_FILE:+token}'` prints path, `0022`, `url token`.

## L8 release, units, lingering

Needs L7, the L4 sign-in and systemd (`systemctl --user show-environment` succeeds; in WSL see windows.md W5).

The block writes a starter profile only when there is none and applies an existing one as it is. It stops at errors.

```sh
(
set -euo pipefail
sudo loginctl enable-linger "$USER"
cd ~/code/plangraph
p=$HOME/.config/plangraph/host-profile.toml
if [ ! -e "$p" ] && [ ! -L "$p" ]; then
t=$(mktemp "$p.XXXXXX")   # a new name: nothing that is there is written through
cat > "$t" <<TOML
host = "$HOST_ID"
python_env = "\$HOME/code/plangraph/.venv"
max_writers = 2

[[drives]]
path = "$WORK_ROOT"
roles = ["build", "worktree"]
order = 1
min_free_gb = 20

[checkouts]
plangraph = "\$HOME/code/plangraph"
TOML
ln "$t" "$p"; rm "$t"   # ln never replaces; a full disk leaves no half profile
fi
plangraph host-sync --install-host-profile ~/.config/plangraph/host-profile.toml
plangraph host-sync --install-env disk-hygiene
pins=$HOME/.config/plangraph/pins.json   # pg-disk-hygiene fails without it
[ -e "$pins" ] || [ -L "$pins" ] || { t=$(mktemp "$pins.XXXXXX"); echo '[]' > "$t"; ln "$t" "$pins"; rm "$t"; }   # mode 0600
plangraph host-sync --install-env worktree-sweep
set -a; . ~/.config/plangraph/host-profile.env; set +a
CARGO_TARGET_DIR=$(pg-spawnd host build-target | jq -er --arg m "$WORK_ROOT" \
  'select(.mount == $m and .primary == $m + "/plangraph/cargo-target") | .primary')
export CARGO_TARGET_DIR
plangraph host-sync --install-release ~/code/plangraph
plangraph host-sync --check-release "$HOME/code/plangraph" --current
sudo -v && plangraph host-sync --promote-process-reader "$PWD"   # disk hygiene fails its run without this reader
plangraph host-sync run --dry-run
systemctl --user list-timers --no-pager
)
```

If it stops at `CARGO_TARGET_DIR`, the build-target probe did not return `.mount` = `$WORK_ROOT`
and `.primary` = `$WORK_ROOT/plangraph/cargo-target`: fix the work disk and keep placement closed.

The profile names the build drive: it writes the mount lists into `plangraph.env`, `host-profile.env` and unit
drop-ins. It lives outside the repository, so run the command again after you edit it. A `DRIFT` line (exit 1) names a
drive that is missing or too full. The `wsl` role adds a cache guard: install it as `deploy/systemd/README.md` says
(`--install-wsl-guard POLICY HOST`), then run
`sudo systemctl daemon-reload && sudo systemctl enable --now pg-wsl-cache-guard.timer` (the install leaves it disabled).
`--install-release` installs every host binary and, per role in `host-roles`, the units of `deploy/manifest.toml`. A
family with a missing input is held and named in its receipt: supply the file and run it again. Copy no unit by hand.

The spawner daemon has no tracked unit (NOT AUTOMATED YET). Write it so it survives a restart. Skip when
`systemctl --user is-enabled pg-spawnd-serve.service` prints `enabled` and `is-active` prints `active`. A daemon that
already runs keeps the old unit: restart it after a change, when no run is active.

```sh
mkdir -p ~/.config/systemd/user
cat > ~/.config/systemd/user/pg-spawnd-serve.service <<'UNIT'
[Unit]
Description=pg-spawnd serve

[Service]
Restart=always
WorkingDirectory=%h/code/plangraph
Environment=PYTHONPATH=%h/code/plangraph/src
Environment=PATH=%h/.local/bin:%h/.cargo/bin:%h/.opencode/bin:/usr/local/bin:/usr/bin:/bin
EnvironmentFile=-%h/.config/plangraph/plangraph.env
ExecStart=%h/.local/bin/pg-spawnd serve

[Install]
WantedBy=default.target
UNIT
systemctl --user daemon-reload
systemctl --user enable --now pg-spawnd-serve.service
systemctl --user is-active pg-spawnd-serve.service
```

The daemon itself stays at normal priority; the runs it starts must not. While a run and a build are active,
`ps -eo ni,comm --sort=ni | grep -E 'claude|codex|cargo|rustc'` prints 10 or more for every agent and 15 or more for
every build. Start a build by hand as `nice -n $((15 - $(nice))) ionice -c 2 -n 7 <command>`. Report any run at 0 (item
HOST-RESOURCE-LIMITS).

Non-interactive SSH does not read `~/.profile`. Behind Windows SSH placement finds tools through
`env.PATH` in the registry entry; set it (register.md). SSH into Ubuntu also needs the L7 lines.

## L9 git identity and hooks

```sh
git config --global user.name  "<fleet commit name>"
git config --global user.email "<fleet commit address>"
git config --global init.defaultBranch main
(
set -euo pipefail
cd "$HOME/code/plangraph"
set -a; . "$HOME/.config/plangraph/host-profile.env"; set +a
CARGO_TARGET_DIR=$(pg-spawnd host build-target | jq -er .primary)
export CARGO_TARGET_DIR
tools/hooks/install_hooks.sh --git
tools/hooks/install_hooks.sh --session-rust
git config core.hooksPath   # prints tools/hooks
)
```

`--git` builds `~/.local/bin/commit-msg` (the release does not); an untracked `tools/hooks/pre-commit` stays.

## L10 logins (operator only)

Inside Ubuntu, after L3 and before readiness (register.md R5); a login in the Windows session does not reach
Ubuntu. Check each login and run its command when the check fails:

| Login | Check | When it fails |
|---|---|---|
| `claude` | `claude auth status` exits 0 | `claude auth login` |
| `codex` | `codex login status` exits 0 | `codex login --device-auth` (no browser needed on the host) |
| `agy` | `agy -p "reply ok"` answers (not tried) | `agy`, sign in when asked |
| `opencode` | `opencode auth list` names each provider the fleet routes use | `opencode auth login <provider>` for each |

The GitHub sign-in is in L4, Tailscale in L1b. Proof: the four checks pass. If readiness reports `sandbox_unavailable`
(Ubuntu restricts user namespaces), the operator adds an AppArmor profile for `bwrap` (NOT AUTOMATED YET).

## Test record

Earlier forms of L1 to L7 ran in containers; L1b, the L4 image (drive set by hand), the release install, both hook
steps and R5 ran on one WSL host. Not tested: a computer restart, the L1b retry drop-in, listener and password-refusal checks,
`tailscale set`, the L4 drive lookup, mount guards and `discard` steps, the pins file, the reader promotion, the L7
startup-file block on a host, the current Codex config step, `agy`, `herdr`, `muse`.
