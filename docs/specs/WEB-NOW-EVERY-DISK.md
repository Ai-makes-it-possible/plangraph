# WEB-NOW-EVERY-DISK

- plan_source. Batch brief ui-15, item WEB-NOW-EVERY-DISK. SHA-256 of the item key c973b6067d7b617fbb0019c04e513ffd3e5883036da9c7b6cd3de73496777f6d
- base commit. cfe252b6b449883fa748e2d63a37e3bb1f5846eb
- card SHA-256. 76eb8e23ad30f5005e1747d947df2a2c53ab5378c3bad08718062f360898082d
- tree SHA-256. d5d084f4d5585a9b3fb0025e08a71a0301b3026c95296fdc389992a5b1c3caa6
- evidence_after_deploy. On each of the four computers, compare the disks of the Now page with df.

## Objective

One row per real disk of a computer with name, used, free and total space, the number of disks, and a mark on each disk that admission watches.

## Decision sources

The item text of batch ui-15 and the readings of 2026-12-24 (which mounts are disks, which are not).

## State and ownership

No state. The mount table of the computer names the disks; the drive list that admission reads (`agent_view_resources.rs::work_drive`) says which are watched, else the disk of the spawner's state folder.

## Call paths

The measurement child of `agent_view_measure.rs` reads the disks beside its four numbers; `agent_view_remote.rs::response` and `carry` keep them for another computer.

## Reuse

The measurement process and its time limit; the drive lookup of `work_drive`.

## Decisions

A disk is a mount of a file system that stores data (local, Windows drive of a WSL computer, network). Left out: temporary and system file systems, system images and boot partitions, and disks below 1 GiB. A disk mounted twice counts once. Used and free are those of df. Each disk has its own time limit; one that does not answer keeps its row with the reason.

## Tests

`agent_view_disks_tests.rs` with a made mount table and made sizes: five disks give five rows; temporary mounts give none; an unreadable disk says so. `ui/tests/now.spec.ts`: the card lists the disks and their number. All fail on the base.

## Non-goals

Alarms on a full disk; changing what admission watches.

## Acceptance

A computer with five disks shows five rows and the number; temporary mounts are left out; an unreadable disk says so.

Written by the implementer before the code; no separate design review ran.
