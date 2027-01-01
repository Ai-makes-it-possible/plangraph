# Rust user setup

Build with `cd rust && cargo build -p plangraph-cli`, then put the resulting
`plangraph` binary on your PATH. This core provides `--version`, `env check`,
`setup apply [--dry-run]`, and `setup check`. Other commands are refused.
Setup performs no live service activation.

`setup apply --dry-run` previews the embedded `setup/manifest.toml`.
`setup apply` installs missing environment defaults; `setup check` reports drift.
On a computer that is not in the host registry yet, both need
`--component bootstrap-files`; see [fleet setup components](setup-components.md).
Activate a Python virtual environment and run
`plangraph setup apply --component ci-dependencies` to install the same hashed
wheel lock that CI uses. `setup check --component ci-dependencies` checks the
environment offline. Adding `--dry-run` to apply previews the install.

Python seats and local preflight checks get Cargo settings from a current
`plangraph rust-build env`, using `USERPROFILE` when `HOME` is unset. During
GitHub Actions toolchain setup, the setup action supplies the CI incremental
setting before that binary is available.

### Cargo from a hand-writer clone

On Linux, run `plangraph rust-build env` in the clone before starting Cargo with
that environment. It reports the host's admitted shared Cargo target along with
the resource settings. It exits with the admission reason when placement is
refused. The command reads the hand-writer roots from the environment or
`$HOME/.config/plangraph/hand-writer-reaper.env`, the same file as the installed
units, even when `XDG_CONFIG_HOME` is set.
Use [the work places setup component](setup-components.md#work-places) to
write that file's hand-writer root, cleaner roots, and shared Cargo target
from the site's directory choices.
If the settings file is unreadable or malformed, the command reports the error
before emitting Cargo settings.
A build-drive hold refuses the command when the clone's drive, the admitted target's drive or
the temporary folder's drive is held, or when the hold record cannot be read.

The selected user home is HOME, with USERPROFILE as a fallback. The env-file path
is PLANGRAPH_ENV_FILE or `<home>/.config/plangraph/plangraph.env`.
Environment loading uses process values, then env-file values, then built-in
PG_URL, PG_LEASE_S and PG_HEARTBEAT_S defaults. Unknown keys are preserved.
Loaded values are returned as data and are never exported into the process environment.
These user-selected paths are configuration conveniences, not trusted security
inputs: a future admission gate must independently establish trusted identity,
config and state paths and check ownership/privacy before using them.

The env file accepts uppercase keys, optional matching quotes, comments on their
own lines and literal values (no expansion). Duplicate keys, invalid syntax and
inline keys containing TOKEN, SECRET, PASSWORD or API_KEY are refused, as are
underscore-separated KEY or PAT name parts. Ordinary PATH/COMPAT names are allowed.
Credential file paths ending in `_FILE` are permitted. Process credentials are
not subject to the env-file prohibition. No env values appear in diagnostics.
Setup preserves existing env values and comments and adds only missing defaults.

The setup contract supports `env` and `text` entries with home-relative targets;
JSON/hook merging is deferred. Unknown fields/formats, invalid env content,
unsafe paths, symlinks at or below home and non-file targets are refused. Optional `platforms`
limits an entry to the named Rust operating systems. Each target produces an
action line. Exit codes: 0 success, 1 check drift, 2 usage/refusal, 3 partial failure.

Changed targets use a same-directory persistent lock, a synced private backup
(last three kept), and a synced temporary file atomically renamed over the target.
Unchanged apply creates no backup. Check and dry-run create no directories or locks.
Unix files use 0600 permissions; reused Unix locks require the current effective
owner and one link, refuse symlink swaps, and are restricted to 0600. Held locks
refuse a competing apply. Windows uses the user's directory ACL for privacy;
lock handles refuse reparse following and deletion. Setup assumes the selected
home and its directories are controlled by the user, without concurrent hostile
ancestor replacement.

Run `cargo test -p plangraph-cli` and
`cargo clippy -p plangraph-cli --all-targets -- -D warnings` from `rust/`.
Linux and Windows CI run the portable setup contract. The suite drives setup and
environment checks through the installed binary's entry point in a temporary home.
Unix also checks filesystem permissions and symlink refusal.

## Temporal pilot preparation

Build the Linux command with `cargo build --locked -p pg-worker-core --bin pg-pilot-preflight`
from `rust/` and put the binary on the pilot host's PATH. The
[pilot runbook](plan/rtp1-live-run.md#pilot-step-a) lists the required settings and commands.

Setup reports `REFUSE setup-repo publishing the allowlist requires hard links` when the filesystem cannot publish the allowlist.
The destination parent must also support nonblocking directory locks.
Preflight validates both `PG_DEPLOYMENT` and `PG_BUILD_ID` with the worker's
Temporal identity rules.

## Keeper oversight timer

On Linux, `plangraph setup apply --component pg-oversight` installs
`pg-oversight.service` and its timer, enables the timer and starts the service
once. Every minute the installed `plangraph oversight run --due` runs the due
checks. On the keeper host the check `keeper.waiting` (every 30 minutes) reports
the rules listed in the [oversight inbox](operations/oversight-inbox.md). Its
findings reach `attended-impl` and `routing`.
The [fleet setup components](setup-components.md) install their user units the same way.

The Python `plangraph-oversight-check` unit is retired (it ran a module outside
the installed release and needed a driver the host does not have). Host-sync
removes its unit files. No unit writes its digest files now: before a run of
`oversight-audit`, write them by hand from a checkout with
`PYTHONPATH=src python3 -m plangraph.keeper.cli oversight-check --no-alarms --out-dir DIR`
(with `--config` or `PG_CONFIG`), then give `oversight-audit` the same `--out-dir DIR`.

The `pg define --check` compatibility entry uses the absolute native binary
from `PLANGRAPH_KEEPER_PARSER` or the local installation, with a 30-second deadline.
The local installation supervises the preview. Set `PLANGRAPH_BIN` to the absolute
path to the supervising CLI when it is installed elsewhere. A parser launch failure
or expired deadline returns a single diagnostic and exit 2.

## Live render timer

On Linux, `plangraph setup apply --component plangraph-render` validates the required names in `~/.config/plangraph/render.env`, backs up replaced systemd units, and enables the timer. `plangraph setup check --component plangraph-render` checks the installed unit files and timer. See the [live-page deployment](../deploy/README.md#live-page).
