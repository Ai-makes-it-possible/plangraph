# Fleet setup components

On a registered host, run `plangraph setup check` to inspect requirements and
`plangraph setup apply` to repair missing parts. Use `--component NAME` to
work on one component. `setup apply --dry-run` reports planned repairs without
writing anything. File defaults continue to come from `setup/manifest.toml`.

Fleet setup reads `hosts.json` in Plangraph's projected configuration directory
(`$XDG_CONFIG_HOME/plangraph` or `~/.config/plangraph`). The registry must
designate this host as `self`. If the process supplies `PLANGRAPH_HOST_NAME`,
it must resolve to the same entry. A missing, invalid, inventory-only or
mismatched identity refuses fleet setup before any changes. Deployment roles
come from `PG_HOST_ROLES`, the local `host-roles` file, or the self entry's
deployment-role setting, in that order.

Host-sync installs [role-scoped user units](../deploy/systemd/README.md) from
the deployment manifest during release rollout.

Before registering the host, use `plangraph setup apply --component bootstrap-files`
to install the default files. The same selector works with `setup check`.
The explicit tool and CI installers can still be selected by name.

`opencode-path` needs no registry. On Linux it names `~/.opencode/bin/opencode`
to the spawner in `plangraph.env` where the daemon's PATH holds no `opencode`
([readiness](../deploy/systemd/README.md)). `setup check`, `setup apply` and host
sync include it; it prints no row where there is nothing to name.

| Component | Applies to | Check and apply |
| --- | --- | --- |
| `wsl-interop` | Linux inside WSL | Checks the live `WSLInterop` handler and its persistent binfmt.d rule. Explicit root apply repairs both. |
| `linux-packages` | Registered Linux hosts, including Linux under WSL | Checks the installed package state and the required executables on `PATH`. Apply requests the missing packages in one bounded, noninteractive apt transaction with the caller's privileges and checks the result. A busy package manager or failed transaction is retryable. |
| `land-app` | `coding-vm` | Checks for `land_app.issuer` and a nonempty, owner-only regular file selected by `land_app.key_file` or its existing default. Setup inspects the key file's metadata. The operator provides both inputs. |
| `keeper-dump-folder` | Hosts with the `keeper` deployment role or the `PG_KEEPER_BACKUP_DIR` setting on their registry entry | Checks that the configured folder is an owner-only directory on the intended drive. Apply creates a missing final directory with mode 0700. |
| `user-scope-oom` | `keeper`, `worker`, `wsl` | The drop-in `scope.d/10-oom-continue.conf` for all user scopes sets `OOMPolicy=continue`, so one process killed for memory does not stop its scope. |
| `opencode-mcp-off` | `keeper`, `worker`, `wsl` | Every entry under `mcp` in `opencode.json` and `config.json` has `enabled` false. |
| `opencode-memory` | `keeper`, `worker`, `wsl` | A lasting `MemoryHigh` and `MemoryMax` drop-in on the opencode service, 3584M each, with `OOMScoreAdjust=500`. |
| `oom-order` | `keeper` | Reads whether earlyoom avoids the Keeper. [The root step](../deploy/oom-policy.md#the-earlyoom-root-step) is an operator input. |
| `fleet-revive` | `keeper` | Installs `pg-fleet-revive.service` and `.timer`, the [restart pass](SESSION-LIFECYCLE.md#restart-pass-for-required-roles), and switches off the interim units `plangraph-session-revive`. |
| `telemetry` | `keeper` | Checks and fills hourly collector and weekly report environment settings. Host sync refreshes both after publishing the controller release binaries. A malformed environment file has its own status row. Setup resolves remote checkout origins to the forge’s current name. During a forge outage it retains a saved repository and fills independent settings. A missing repository is reported as `missing-not-checked`. With neither a readable checkout origin nor a stored repository, setup waits to create the hourly settings file. When `host-sync --install-env throughput` cannot read the origin while creating that file, the error names the checkout. See [throughput telemetry](throughput-telemetry.md). |

The dump path must be absolute and free of symlink traversal, with an existing
parent on the deepest matching drive in the local `host-profile.toml`. If
that drive is missing or unmounted, apply refuses folder creation. There is
no fallback folder on the root filesystem. Unsafe existing entries need
operator attention. A one-time exception belongs in the Keeper work record.
There is no local exemption file.

`user-scope-oom`, `opencode-mcp-off`, `opencode-memory` and `fleet-revive` need Linux with a user
systemd; apply refuses with `no-user-systemd` otherwise. `oom-order` only reads a file.
`opencode-mcp-off` changes only the `enabled` values and keeps every other byte. The first
edit of a file leaves an owner-only copy `<file>.plangraph-before-mcp-off`; a copy that is not
whole stops the edit with `backup-failed`. A file that cannot
be parsed, or a link, is refused. `opencode.jsonc` is not edited: a check reports it as
`not-checked` when it names `mcp`.

The registry entry of the host may set `PG_OPENCODE_UNIT` (default `opencode.service`),
`PG_OPENCODE_MEMORY_HIGH` and `PG_OPENCODE_MEMORY_MAX`. A limit set with
`systemctl set-property` takes precedence over the drop-in.

`fleet-revive` switches the interim units off only after the new timer is active and one run
of its service has succeeded. Install `pg-spawnd` and its ops directory first
([controller startup](SESSION-LIFECYCLE.md#controller-startup-and-shutdown)).

The deployment manifest declares named components with an explicit platform
and registry-ID or deployment-role selectors. Each entry has one typed kind.
The package inventory is the source for Linux setup L1. Site configuration,
credentials and dump paths stay local. Report rows use component IDs, logical
requirement names and static statuses. A component outside the host's scope
reports `out-of-scope`.

## Owner answer notices

Run `plangraph setup check --component pg-owner-web` as the service user with
the service unit's environment, including `XDG_CONFIG_HOME` and
`PLANGRAPH_ENV_FILE`. A different environment can select a different file.
The check prints the resolved path of `owner-web.toml`.

Exit 0 reports `ready` when the service can use the configured pass folder,
notice files and locks, read any existing delivery ledger, and see an active
wait holding the overseer role's lock. Exit 1 reports `unknown` with the
reason. A valid seen mark without an active wait supplies the last wait's
end time. Exit 2 reports `unknown` with a settings error. The check leaves the pass folder
untouched and omits the contents of the settings file.

## Work places

Run `plangraph setup check --component work-places` to check [the site's work
directories](site-config.md#work-places). The report names the computer, the
setting, and any missing directory, disallowed drive, or operator override.
The component is available on Linux, including WSL. General setup includes it
when the site file declares work places. An unreadable site file or malformed
top-level work-place declaration stops general setup before it makes other
repairs. A `work_places` key inside an unrelated table does not select this
component.

Full setup rechecks work places after completing the other repairs.
A host-sync service that builds releases locally must set `CARGO_TARGET_DIR`.
For ordered release builds, setup checks the explicit target against the
first writable mount and validates alternative output paths. The selected
target can differ from the writer target. Native writers require configured
build mounts. Setup checks pinned order and pool paths without measuring
free space. To omit a local target, a build host must supply a verified
receipt for the candidate binaries, selected Keeper backups, controllers,
disk hygiene and required hooks.
Setup reports new overrides when it rechecks the settings under the lock.
Setup compares the settings file with its locked snapshot just before
replacement and stops if it detects a change. An editor that ignores the
lock can still save between that comparison and the replacement.

An operator override of `PLANGRAPH_HAND_WRITER_ROOT` must name an existing
absolute directory outside `must_not_grow`. The `no-placement-reader`
warning means this setting does not control where checkouts are created.
Setup checks Cargo output against the cleaner roots in use and any roots
it would add.

`plangraph setup apply --component work-places` adds the missing settings to
`~/.config/plangraph/hand-writer-reaper.env` once the directories are present
and allowed. Setup checks operator values using the environment file order of
the affected services and reports and keeps different values. When settings
are missing, dry-run checks the settings directory and lock path before
showing proposed additions. An already configured site needs no write lock. The
hand-writer root is also the default scan root for the cleaner.

## WSL executable interop

`plangraph setup check --component wsl-interop` reports `missing`, `wrong`,
`good` or `unreadable` for the live kernel handler and its persistent rule.
It reports `not needed` off WSL. The setup binary supplies this local kernel
check so host-sync can still read the deployment manifest during upgrades.
The explicit component needs no user registry. If the handler or rule needs
repair, a full apply reports the root step and returns exit code 1 unless
another error takes precedence. Run `sudo "$(command -v plangraph)" setup apply
--component wsl-interop` as one command from the account that can find
`plangraph`.

Apply writes `/etc/binfmt.d/WSLInterop.conf` for systemd-binfmt to load on
restart. Before replacing a different rule it saves an owner-only backup
beside the file as `WSLInterop.conf.plangraph-backup-<timestamp>`.
Apply also repairs and reads back the live registration, with MZ at offset
zero, interpreter `/init` and flags `PF`. A dry run only reads.

## Exit codes

Exit code 0 means the selected checks passed or the proposed dry run completed.
Exit code 1 reports missing requirements, drift or operator inputs that are
still needed. Exit code 2 reports a refusal or a failed operation to retry.
The existing file installer uses exit code 3 for a partial file apply.
