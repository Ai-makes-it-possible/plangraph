# Backing space for native writer work drives

Native starts use guest-space admission while backing checks are staged. The staged preview uses the local host profile and requires a trusted live attachment verifier before reading a sparse disk's Windows backing volume. A profile entry alone supplies the expected VHDX path. Windows volume evidence must identify DrvFS, including for 9p mounts.

In the staged check, the guest and its backing each meet their own byte floor, percentage rule, and start demand. Most-free selection compares the smaller available byte count. Ordered selection can skip a full backing volume, and pinned work selection checks only its configured drive. Each unfinished writer contributes once to demand on each potential Windows volume, including direct Windows work mounts.

## Remaining receiver checks

Before enabling the guard, verify live attachments for every configured sparse work mount using a trusted host source. Compare the live guest attachment to the exact resolved profile VHDX. An unverified or mismatched attachment cannot participate in backed placement.

- In `rust/pg-spawnd/src/native_start_drives.rs::start_drives_with`, pass the default checkout path into receiving admission on hosts without configured work mounts, so the actual filesystem of that path can be verified.
- In `rust/pg-spawnd/src/native_start_drives.rs::reserve_drives_with`, recheck the selected identities and current space after the checkout path is prepared and immediately before `run::lifecycle::publish` while the writer admission lock is held. Publication is the point to retain backing observations for later starts and coordinate cursor advancement with success.
- For build volumes, extend `rust/worker-core/src/writer_start.rs::StartProbe::sample` and `rust/worker-core/src/cargo_build_profile.rs::start_build` and `resolve_native_with`. Build eligibility and revalidation of a supplied pin need paired readings and verified SSD media.
- Feeder previews still pass guest samples into `writer_start::next_start` from `rust/plangraph-cli/src/feeder/start_disk.rs`.
