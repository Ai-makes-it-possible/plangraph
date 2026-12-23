# plangraph host-setup

Brings an Ubuntu computer, native or inside WSL2, to the wanted state. Every step checks
first, so a second run changes nothing that is already right. The design is
[AUTOOS-OUT-S6-INSTALLER](specs/AUTOOS-OUT-S6-INSTALLER.md). This build holds its first
slice: the command and the steps `priority`, `packages`, `workdisk`, `trim` and `linger`.
The rest of the manual procedure stays in [the host-setup skill](../skills/host-setup/SKILL.md).

## Command

```
plangraph host-setup plan|check|apply --host ID [--user NAME] [--class worker|restricted]
  [--site FILE] [--repo URL] [--work-root PATH] [--only STEP,...] [--json] [--yes]
  [--vendor-installers] [--shared] [--trusted-admins] [--firewall] [--image-gb N]
  [--work-device DEVICE] [--memory-gb N] [--opened]
```

- `plan` lists every step with its state and undo text. `check` observes. Neither changes a
  file, and both run without root. An observation that cannot run reads `missing`.
- `apply` needs `--yes`, and root for every step of this build. It refuses before any change
  otherwise.
- `--user` is the fleet user. It defaults to the current user and is required for root.
- `card` is not part of this build. `--opened` is accepted and read by a later step.
- Exit codes: 0 all done (`plan`: listed), 1 `check` found something missing, 2 refused,
  invalid or failed, 3 only waits remain.
- With `--json` the report is the last line of the output; what `apply` commands print comes
  before it.

## Saved values and log

A root `apply` writes `/etc/plangraph/host-setup.toml` (root-owned, 0644) before its first
step: the answers and, in a `[site]` table, the site sheet. Later runs use them as defaults.
A yes/no flag stays saved; a run with `--shared` records `--trusted-admins` exactly as given.
Another `--host` than the saved one is refused. A computer set up by hand has no saved values:
when its fleet user already has `~/.config/plangraph/plangraph.env`, `apply` needs
`--work-root`, so that no second work disk is made. On bare Ubuntu the computer counts as
shared when the `sudo` group holds another account than the one that ran `sudo`.

`apply` appends one line per evaluated step to `/var/log/plangraph/host-setup.log`:
`<UTC time> <step> <ok|changed|wait|skip|fail> <detail>`. A failed step stops the run. One
`apply` runs at a time.

The site sheet is TOML without secrets and unknown keys are refused: `keeper_url`,
`controller_public_key`, `commit_name`, `commit_email`, `data_repo`, and optionally
`controller_lan`, `controller_tailnet`, `opencode_providers`.

## Steps

| Step | What it brings about | Undo |
| --- | --- | --- |
| `priority` | `umask 022` as first line of `~/.profile` and `~/.bashrc`; a drop-in for the fleet user's slice with `CPUWeight=20`, `IOWeight=20` and, on native Ubuntu, `MemoryHigh` from `--memory-gb` | remove the line and the drop-in, `systemctl daemon-reload` |
| `packages` | gh jq ripgrep bubblewrap python3 python3-dev python3-venv unzip xz-utils openssh-client ufw | `apt-get remove` by hand |
| `workdisk` | the work root is its own file system, mounted from its `fstab` row and owned by the fleet user | unmount and remove the row; image and data stay |
| `trim` | WSL only: drop-ins that clear `ConditionVirtualization` of `fstrim.timer` (daily) and `fstrim.service` | remove the drop-ins, `systemctl daemon-reload` |
| `linger` | the fleet user's services run without a session | `loginctl disable-linger` |

## Work disk

Without `--work-device` and without an existing `fstab` row, the step makes a sparse ext4
image `/var/lib/plangraph-work.img` of `--image-gb`, or of the free space less 20 percent of
the disk (under WSL the Windows drive `C:`). It stops below 40 GB. The image is formatted
under a temporary name and published whole; its UUID is recorded in `<image>.uuid`. An
existing file there is used only when it is a root-owned 0600 ext4 image with the recorded
UUID, and is never written to otherwise.

`--work-device` names a device or `UUID=...`. An ext4 device is used as it is. Any other
content is formatted only after the owner types `yes format DEVICE` in a terminal; `--yes`
does not stand for it. A mounted device, the root device, a device with partitions and a
device that `fstab` mounts elsewhere are refused.

An existing `fstab` row is kept. What is mounted must be what the row names; anything else
waits, and nothing is formatted or remounted. A mount without a row waits too, except under
`/mnt/wsl/`, where the disk file of the guide's Windows task is accepted.

## Readiness

A saved readiness record that carries drive drift is refused at placement, whatever its age
or origin.
