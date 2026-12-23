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
  [--memory-gb N] [--opened]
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
step: the answers and, in a `[site]` table, the site sheet. Later runs use them as defaults,
and an unchanged file is not written again. Only an absent file counts as none saved; one that
cannot be read is refused.
A yes/no flag stays saved; a run with `--shared` records `--trusted-admins` exactly as given.
Another `--host` than the saved one is refused. A computer set up by hand has no saved values:
when its fleet user already has `~/.config/plangraph/plangraph.env`, `apply` needs
`--work-root`, so that no second work disk is made. On bare Ubuntu the computer counts as
shared when another account than the one that ran `sudo` is in the `sudo` group, as a member
or by its primary group.

`apply` appends one line per evaluated step to `/var/log/plangraph/host-setup.log` (mode 0600):
`<UTC time> <step> <ok|changed|wait|skip|fail> <detail>`. Before a change it appends a line
`<UTC time> <step> undo <what was there>`; of a drop-in it names the file and only the settings
this installer writes. A probe that gives no answer fails the step. A failed step stops the
run. One `apply` runs at a
time. A report that cannot be written ends the run with exit 2.

A command run as the fleet user gets `HOME`, `PATH`, `PG_URL` and `XDG_RUNTIME_DIR` and no
other value of `~/.config/plangraph/plangraph.env`; a `PG_URL` with a user part,
a query or a fragment is refused.

The site sheet is TOML without secrets and unknown keys are refused: `keeper_url`,
`controller_public_key`, `commit_name`, `commit_email`, `data_repo`, and optionally
`controller_lan`, `controller_tailnet`, `opencode_providers`.

## Steps

| Step | What it brings about | Undo |
| --- | --- | --- |
| `priority` | `umask 022` as first line of `~/.profile` and `~/.bashrc`; a drop-in for the fleet user's slice with `CPUWeight=20`, `IOWeight=20` and, on native Ubuntu, `MemoryHigh` from `--memory-gb` | remove the line and the drop-in, `systemctl daemon-reload` |
| `packages` | gh jq ripgrep bubblewrap python3 python3-dev python3-venv unzip xz-utils openssh-client ufw | `apt-get remove` by hand |
| `workdisk` | a mounted work root the fleet user can write to, with its `plangraph` folders | for an image: unmount and remove the row; image and data stay |
| `trim` | WSL only: drop-ins that clear `ConditionVirtualization` of `fstrim.timer` (daily) and `fstrim.service`; done only with the daily schedule loaded | remove the drop-ins, `systemctl daemon-reload` |
| `linger` | the fleet user's services run without a session | `loginctl disable-linger` |

## Work disk

No device is ever formatted and no device is named to this command. A usable work root is what
the check of the release build target accepts, write checks included and asked for the fleet
user: a mount point on its own device, writable, with a safe `plangraph/cargo-target` layout.
A mount list that cannot be read is `missing` in `check` and refused by `apply`. Two cases
lead to a usable work root:

- A file system is mounted on the work root. It is used as it is. The step makes only the
  missing folders `plangraph/{worktrees,cache,cargo-target,sccache}`, as the fleet user. A
  folder that belongs to somebody else is named and refused. A file system that is not this
  installer's image needs 20 GiB free, counted in bytes. When `fstab` has a row for the work
  root, what is mounted must be its source: for a loop device the file behind it counts too,
  and for Btrfs the subvolume in brackets is not part of the device.
- Nothing is there: then the step makes the sparse ext4 image `/var/lib/plangraph-work.img` of
  `--image-gb`, or of the free space less 20 percent of the disk (under WSL the Windows drive
  `C:`), stops below 40 GiB, adds its `fstab` row and mounts it. The image is formatted under
  a temporary name and published whole.

The image's UUID is recorded in `<image>.uuid` and checked before every use, also when the
image is mounted already; a different UUID is refused. A mounted image without a record, as
the guide of the skill makes it, is somebody's own: with `--work-root` naming exactly that
folder it is used as it is, without the name it is refused. An unmounted file at the image's
path is mounted only when it is a root-owned 0600 ext4 image with the recorded UUID, and is
never written to otherwise.

The `fstab` row of the image carries `discard`, so that freed space returns to the disk. An
older row without it reads `missing` with the row and the command; `apply` adds only that
option to the row for the image's path on the work root and remounts with it. That holds for an
image without a record too, when `--work-root` names its folder; the file is not written. No
other row is touched.

Everything else waits or is refused and nothing is mounted or changed: a folder that is no
mount point, a work root with files in it where something would be mounted over them, an
`fstab` row that names another source, and any row whose mount point contains `..`. A source
is repeated in a report only when it cannot carry a login.

The folder is checked for files again right before the mount; a file written in the moment
between that check and the mount is hidden by it.

`/etc/fstab` is changed under the lock that `plangraph runner install` takes too, keeping its
owner and mode, and is compared with what was read right before the rename; observations read
it without the lock. An editor that saves the table inside the rename itself loses that save.

## Readiness

A saved readiness record that carries drive drift is refused at placement, whatever its age
or origin.
