# Backing space for native writer work drives

When a receiving writer selects a configured work drive on WSL, it verifies the worktree root on the guest mount and reads the Windows volume containing the exact VHDX bound to that mount in the local host profile. A work drive mounted directly as a Windows filesystem uses its own reading. Missing bindings, failed reads, expired observations, and identity changes during sampling make a candidate ineligible.

The guest and backing filesystems each meet the drive's byte floor, percentage rule, and start demand using their own capacity. Most-free selection compares the smaller available byte count. Ordered selection can skip a full backing volume, and pinned work selection still checks only the first drive. Round robin advances through eligible drives under its existing cursor lock. Until writer records carry backing volume identities, each unfinished writer contributes once to the demand on each possible backing volume. Guest demand still uses the writer's checkout and build mount.

## Remaining receiver checks

- In `rust/pg-spawnd/src/native_start_drives.rs::start_drives_with`, pass the default checkout path into receiving admission on hosts without configured work mounts, so the actual filesystem of that path can be verified.
- In `rust/pg-spawnd/src/native_start_drives.rs::reserve_drives_with`, recheck the selected identities and current space after the checkout path is prepared and immediately before `run::lifecycle::publish` while the writer admission lock is held. Publication is the point to retain backing observations for later starts and coordinate cursor advancement with success.
- For build volumes, extend `rust/worker-core/src/writer_start.rs::StartProbe::sample` and `rust/worker-core/src/cargo_build_profile.rs::start_build` and `resolve_native_with`. Build eligibility and revalidation of a supplied pin need paired readings and verified SSD media.
- Feeder previews still pass guest samples into `writer_start::next_start` from `rust/plangraph-cli/src/feeder/start_disk.rs`.
