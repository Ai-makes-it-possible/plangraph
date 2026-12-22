# Linux part (Ubuntu 26.04 or 24.04, native or inside WSL2)

## Contents

L1 packages, L2 toolchains, L3 agent CLIs, L4 repositories, L5 build, L6 Python,
L7 configuration, L8 release and units, L9 git identity and hooks, L10 logins. Test record at the end.

Blocks marked `bash` run without logins and without systemd (they were run in a container).
Blocks marked `sh` need a login, systemd, a token or a second host.
Run as the fleet user, a normal user with sudo. Every block can be repeated.

Set these first in every shell (values come from the operator or the controller session):

```sh
export REPO_SLUG=<owner>/plangraph        # public code repository
export DATA_SLUG=<owner>/<data-repo>      # private router data repository
export HOST_ID=<host-id>                  # lowercase, letters digits hyphens
export WORK_ROOT=<work-root>              # disk for builds and worktrees, e.g. a mounted data disk
```

## L1 packages

Check: `command -v git gh jq rg clang cc bwrap` prints seven lines. Then skip.

```bash
export DEBIAN_FRONTEND=noninteractive
sudo apt-get update -q
sudo apt-get install -y -q git gh jq curl ca-certificates build-essential clang pkg-config \
  libssl-dev unzip xz-utils python3 python3-dev python3-venv ripgrep bubblewrap openssh-client
git --version && gh --version | head -1 && rg --version | head -1
```

Fails: `dpkg` lock held means unattended upgrades run; wait and repeat.
Docker is optional: use it only when `command -v docker` already succeeds. Do not install it.

## L2 toolchains

Check: `rustc +1.100.0 --version; node --version; uv --version; protoc --version`. Skip what is present.
The Rust pin is `rust-toolchain.toml`; keep the number below equal to its `channel`.

```bash
mkdir -p "$HOME/.local/bin"
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
grep -qs 'plangraph-path' "$HOME/.profile" || \
  echo 'export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH" # plangraph-path' >> "$HOME/.profile"
command -v rustup >/dev/null || curl -fsSL https://sh.rustup.rs | sh -s -- -y --default-toolchain none --profile minimal
rustup toolchain install 1.100.0 --profile minimal -c rustfmt -c clippy
rustup default 1.100.0
command -v uv >/dev/null || curl -fsSL https://astral.sh/uv/install.sh | sh
```

Node 22 (official tarball, checksum verified; works on both Ubuntu releases):

```bash
if ! node --version 2>/dev/null | grep -q '^v22\.'; then
  d=$(mktemp -d)
  base=https://nodejs.org/dist/latest-v22.x
  curl -fsSL "$base/SHASUMS256.txt" -o "$d/sums"
  f=$(awk '/linux-x64.tar.xz$/{print $2}' "$d/sums")
  curl -fsSL "$base/$f" -o "$d/$f"
  (cd "$d" && grep " $f\$" sums | sha256sum -c -)
  mkdir -p "$HOME/.local/node"
  tar -xJf "$d/$f" -C "$HOME/.local/node" --strip-components=1
  for b in node npm npx; do ln -sfn "$HOME/.local/node/bin/$b" "$HOME/.local/bin/$b"; done
  rm -rf "$d"
fi
node --version
```

protoc 29.3 (the distribution package is older than the fleet uses):

```bash
if ! protoc --version 2>/dev/null | grep -q '29\.3'; then
  d=$(mktemp -d)
  curl -fsSL https://github.com/protocolbuffers/protobuf/releases/download/v29.3/protoc-29.3-linux-x86_64.zip -o "$d/p.zip"
  unzip -oq "$d/p.zip" 'bin/*' 'include/*' -d "$HOME/.local"
  rm -rf "$d"
fi
protoc --version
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

`agy` (Antigravity CLI): NOT AUTOMATED YET, no installer is recorded in this repository.
Follow the vendor's CLI page (https://antigravity.google/docs/cli/reference/), then check `agy --version`.
`herdr` is needed only where an operator runs interactive fleet sessions on the host; a
placement worker does not need it. NOT AUTOMATED YET.
Fails: an npm permission error means the `--prefix` was dropped.

## L4 repositories and folders

Check: `git -C ~/code/plangraph rev-parse --short HEAD`.

```bash
mkdir -p "$HOME/code" "$HOME/code/plangraph-worktrees"
[ -d "$HOME/code/plangraph/.git" ] || git clone "https://github.com/${REPO_SLUG:?}.git" "$HOME/code/plangraph"
git -C "$HOME/code/plangraph" fetch -q origin
git -C "$HOME/code/plangraph" log -1 --oneline
```

Private data repository and the hook checkout (needs `gh auth login`, step L10):

```sh
[ -d ~/code/plangraph-data/.git ] || gh repo clone "$DATA_SLUG" ~/code/plangraph-data
[ -d ~/code/plangraph-hooks/.git ] || git clone "https://github.com/$REPO_SLUG.git" ~/code/plangraph-hooks
sudo install -d -o "$USER" "$WORK_ROOT/plangraph" "$WORK_ROOT/plangraph/worktrees" \
  "$WORK_ROOT/plangraph/cache" "$WORK_ROOT/plangraph/cargo-target" "$WORK_ROOT/plangraph/sccache"
```

## L5 build the binaries

No download of prebuilt binaries exists: every host builds. NOT AUTOMATED YET before `plangraph` exists.
Check: `plangraph --version && pg-spawnd host check-spawn-host --help` runs. Then skip to L6.
One Cargo build at a time; the first one takes many minutes.

```bash
cd "$HOME/code/plangraph"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/plangraph/cargo-target}"
cargo build --locked --release --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph --bin host-sync
cargo build --locked --release --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd --bin plangraph-spawn
for b in plangraph host-sync pg-spawnd plangraph-spawn; do install -m 0755 "$CARGO_TARGET_DIR/release/$b" "$HOME/.local/bin/$b"; done
plangraph --version
plangraph host-sync --check-protoc
```

Then the pinned compiler cache:

```bash
plangraph setup apply --component sccache
plangraph setup check --component sccache
```

Fails: out of memory means too many jobs; repeat with `CARGO_BUILD_JOBS=4`.

## L6 Python environment

The spawner and the readiness probe still import the checkout's Python sources.
Check: `~/code/plangraph/.venv/bin/python -c 'import pytest, xdist'`.

```bash
cd "$HOME/code/plangraph"
[ -x .venv/bin/python ] || uv venv --seed .venv
uv pip install --python .venv/bin/python --require-hashes -r requirements-ci.txt
.venv/bin/python -c 'import pytest, xdist; print("python ok")'
PYTHONPATH=src .venv/bin/python -c 'import plangraph; print("spawner sources ok")'
```

## L7 configuration

Files live in `~/.config/plangraph/`. Never print them. List names with `ls`.

```bash
install -d -m 0700 "$HOME/.config/plangraph"
plangraph setup apply
plangraph setup check
```

Hand steps, NOT AUTOMATED YET (mode 0600 each; contents: register.md R2 to R4):

| File | Holds |
|---|---|
| `host-roles` | `worker` |
| `plangraph.env` | `PG_URL`, `PG_TOKEN_FILE`, `PLANGRAPH_HOST_NAME`, `PLANGRAPH_BUILD_MOUNTS`, `PLANGRAPH_WORKTREE_MOUNTS` |
| `hosts.json` | this host's registry entry, `self` = host id |
| `site.toml` | from `examples/site.toml.example`: `[keeper] url`, `[keeper.profiles.host-<id>] token_file` |
| `host-sync.json` | `repo`, `github_repo`, `host`, `canary` (= host id), `shared_state` (a local folder), `whoami`, `spawn` |
| `host-sync.env` | `PATH` with `~/.local/bin` and `~/.cargo/bin`, `CARGO_TARGET_DIR` |
| `host-<id>.token`, `<id>-spawnd.token` | written by the router, see register.md |
| `omniroute-base-url`, `omniroute-client.key` | gateway legs; the router or operator places them |

`canary` is this host because `shared_state` is not mounted from another host; a follower
would wait forever for a canary receipt.

## L8 release, units, lingering

Needs L7, `gh auth login` and systemd (`systemctl --user show-environment` succeeds; in WSL see windows.md W5).

```sh
sudo loginctl enable-linger "$USER"
cd ~/code/plangraph
export CARGO_TARGET_DIR="$(pg-spawnd host build-target | jq -r .primary)"
plangraph host-sync --install-release ~/code/plangraph
plangraph host-sync --check-release ~/code/plangraph "$(git rev-parse HEAD)"
plangraph host-sync run --dry-run
systemctl --user list-timers --no-pager
```

`--install-release` installs every host binary and, per role in `host-roles`, the units of
`deploy/manifest.toml`. A family with a missing input is held and named in its receipt: supply
the file and run the same command again. Do not copy unit files by hand.

The spawner daemon has no tracked unit (NOT AUTOMATED YET). Write it so it survives a restart:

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

Non-interactive SSH does not read `~/.profile`. Placement finds tools through `env.PATH` in the
registry entry; set it (register.md).

## L9 git identity and hooks

```sh
git config --global user.name  "<fleet commit name>"
git config --global user.email "<fleet commit address>"
git config --global init.defaultBranch main
cd ~/code/plangraph-hooks
CARGO_TARGET_DIR="$(pg-spawnd host build-target | jq -r .primary)" tools/hooks/install_hooks.sh --git
tools/hooks/install_hooks.sh --session-rust
git -C ~/code/plangraph config core.hooksPath   # points into the hook checkout
```

If the last line does not point into `plangraph-hooks`, set it with
`git -C ~/code/plangraph config core.hooksPath ~/code/plangraph-hooks/tools/hooks`.

## L10 logins (operator only)

```sh
gh auth login            # HTTPS, device code
gh auth setup-git
claude                   # then /login
codex login              # or: codex login --device-auth
agy                      # sign in when asked
sudo tailscale up        # native Linux only; under WSL tailscale runs on Windows
```

Proof: `gh auth status`, `codex login status`, `claude --version` followed by one prompt.
Codex must trust the checkout, else readiness reports it: add to `~/.codex/config.toml`
(do not print that folder) `[projects."<home>/code/plangraph"]` with `trust_level = "trusted"`.
Ubuntu restricts unprivileged user namespaces; if readiness reports `sandbox_unavailable`,
the operator adds an AppArmor profile for `bwrap` (NOT AUTOMATED YET).

## Test record

2026-12-22, fresh `ubuntu:26.04` container, normal user with sudo, no logins, no systemd.

Run and passed (exit 0; a second pass over the same container also passed): every `bash` block,
that is L1, L2, L3 (claude, codex, opencode), the public clone of L4, L5 (build,
`--check-protoc`, sccache), L6, and `plangraph setup apply`/`check` of L7. The first pass found
the missing `python3-dev` (link error `-lpython3.14`), now in L1. The `pg-host-readiness` build
of register.md R5 also passed. The Codex version pin was added after the run (the unpinned
install gave 0.179.0).

Not run: Ubuntu 24.04, WSL, `agy`, `herdr`, the private clones and work folders of L4, the hand
files of L7, L8, L9, L10, all of windows.md and register.md beyond that one build.
