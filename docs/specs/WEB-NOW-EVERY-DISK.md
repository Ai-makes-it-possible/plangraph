# WEB-NOW-EVERY-DISK

- plan_source. Batch brief ui-15, item WEB-NOW-EVERY-DISK. SHA-256 of the item key c973b6067d7b617fbb0019c04e513ffd3e5883036da9c7b6cd3de73496777f6d
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. 8c2fad78d6fa2cc83d9b11881462f819dbe8b23ba18e68dbe9b53d62566f95bb
- tree SHA-256. 847cfbd61ff2510543a0a0a198643f85222fdb88f2cce01c0438278bbc971ea8
- evidence_after_deploy. On each of the four computers, compare the disks of the Now page with df.

## Objective

Now shows one named history row per real disk. Details holds the disk count, used, free and total space, and the mark on each disk that admission watches.

## Decision sources

The item text of batch ui-15 and the readings of 2026-12-24 (which mounts are disks, which are not).

## State and ownership

No state. The mount table of the computer names the disks; the drive list that admission reads (`agent_view_resources.rs::work_drive`) says which are watched, else the disk of the spawner's state folder.

## Call paths

The measurement child of `agent_view_measure.rs` reads the disks beside its four numbers; `agent_view_remote.rs::response` and `carry` keep them for another computer.

## Reuse

The measurement process and its time limit, the drive lookup of `work_drive`, and the account-name rule shared by disks and agent processes.

## Decisions

A disk is a mount of a file system that stores data (local, Windows drive of a WSL computer, network). Left out: temporary and system file systems, system images and boot partitions, and disks below 1 GiB. A disk mounted twice counts once, shows at its shortest mount point and is watched when admission writes below any of them. A mount in a home or on a removable medium is named by its last folder, or `home` or `media` where that would be a user's name, with a number for a second of the same name. A nested data mount such as `/mnt/media/films` uses its last folder. Used and free are those of df. Each disk has its own time limit; one that does not answer keeps its row with the reason.

A mount directly below a nested `home` directory also uses the label `home`.
Under an account folder, a named data volume such as `archive` keeps its own label.

## Tests

`agent_view_disks_tests.rs` with a made mount table and made sizes: five disks give five rows; temporary mounts give none; an unreadable disk says so. `ui/tests/now.spec.ts`: the card lists the disks and their number. All fail on the base.

## Non-goals

Alarms on a full disk; changing what admission watches.

## Acceptance

A computer with five disks shows five rows and the number; temporary mounts are left out; an unreadable disk says so.

Written by the implementer before the code; no separate design review ran.

## Drive limits for Telemetry

The disk section sends the measured rows before reading the trusted host profile so the rows survive a profile timeout. It expands `~/` and `$HOME/` with the collector's home. An existing home folder contributes its reserve to the mount that holds it, including `/`. The deepest mount takes precedence and each disk uses the largest `min_free_gb` from the profiles that match it. A leftover mount directory outside the home stays unmounted when its profile path has no matching data mount. Unmounted profiled drives and failed measurements keep their rows with null numeric readings. Without a profile, the collector lists the measured disks with null reserves. Older collectors also leave the reserve unknown.

For a WSL guest filesystem, the collector first uses an explicit profile VHDX. For `/` it next looks up the distribution's root VHDX in the Windows Lxss registry, and then uses the same `pgwork` mount-name rule as for other guest filesystems. The registry lookup uses `WSL_DISTRO_NAME` when set and accepts a sole distribution record when the name is absent. The collector hands over the initial disk readings before the lookup, tries at most three of the newest listening interop sockets with up to two seconds per call within the disk deadline, and keeps a successful drive letter in its state until the next boot.

The distinct `usable_free_gb` field is the smaller of guest and Windows available space. A missing Windows measurement leaves usable space unknown, even when its letter is known. The guest reports unknown backing explicitly when the mapping is unavailable. Windows drive letters are limited to the form `E:`, and names use the existing mount and publication masks.

The `profiled` field identifies disks and missing drive rows associated with a host profile. The Telemetry card uses it to retain unmounted profile drives while hiding missing folders without a profile entry.

The collector test `section_reads_the_trusted_host_profile` supplies a registry checkout and profile file to the disk section. It checks home-relative reserves on the root mount, VHDX precedence and the masked unmounted row. It also measures the same fixture before the profile file exists.
