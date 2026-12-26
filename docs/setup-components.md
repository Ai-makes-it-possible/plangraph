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

Before registering the host, use `plangraph setup apply --component bootstrap-files`
to install the default files. The same selector works with `setup check`.
The explicit tool and CI installers can still be selected by name.

`opencode-path` needs no registry. On Linux it names `~/.opencode/bin/opencode`
to the spawner in `plangraph.env` where the daemon's PATH holds no `opencode`
([readiness](../deploy/systemd/README.md)). `setup check`, `setup apply` and host
sync include it; it prints no row where there is nothing to name.

| Component | Applies to | Check and apply |
| --- | --- | --- |
| `linux-packages` | Registered Linux hosts, including Linux under WSL | Checks the installed package state and the required executables on `PATH`. Apply requests the missing packages in one bounded, noninteractive apt transaction with the caller's privileges and checks the result. A busy package manager or failed transaction is retryable. |
| `land-app` | `coding-vm` | Checks for `land_app.issuer` and a nonempty, owner-only regular file selected by `land_app.key_file` or its existing default. Setup inspects the key file's metadata. The operator provides both inputs. |
| `keeper-dump-folder` | Hosts with the `keeper` deployment role or the `PG_KEEPER_BACKUP_DIR` setting on their registry entry | Checks that the configured folder is an owner-only directory on the intended drive. Apply creates a missing final directory with mode 0700. |
| `pg-fleet-series` | Linux worker and WSL deployment roles | Apply installs the release's `pg-fleet-series` executable and enables its user timer. Check names the local host with unit drift and each registered worker whose latest history reading is missing, unreadable, unreachable, or expired. |

The dump path must be absolute and free of symlink traversal, with an existing
parent on the deepest matching drive in the local `host-profile.toml`. If
that drive is missing or unmounted, apply refuses folder creation. There is
no fallback folder on the root filesystem. Unsafe existing entries need
operator attention. A one-time exception belongs in the Keeper work record.
There is no local exemption file.

The deployment manifest declares named components with an explicit platform
and registry-ID or deployment-role selectors. Each entry has one typed kind.
The package inventory is the source for Linux setup L1. Site configuration,
credentials and dump paths stay local. Report rows use component IDs, logical
requirement names and static statuses. A component outside the host's scope
reports `out-of-scope`.

Exit code 0 means the selected checks passed or the proposed dry run completed.
Exit code 1 reports missing requirements, drift or operator inputs that are
still needed. Exit code 2 reports a refusal or a failed operation to retry.
The existing file installer uses exit code 3 for a partial file apply.
