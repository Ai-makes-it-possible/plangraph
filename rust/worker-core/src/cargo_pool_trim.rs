//! Per-slot and whole-pool size trimming for idle Cargo target slots.
use crate::{
    cargo_cache::try_exclusive_lease,
    cleanup_policy::{self, Policy},
    disk_hygiene::{scan, Report},
    shared_target,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[cfg(target_os = "linux")]
use {
    crate::disk_hygiene::HygieneInventory,
    std::time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
const PROCESS_INVENTORY_BUDGET: Duration = Duration::from_secs(5);

fn remove_path(
    path: &Path,
    end: Option<std::time::Instant>,
    timed: impl FnOnce() -> bool,
) -> io::Result<()> {
    // Every probe of the path is done before the last step.
    let file = path.is_symlink() || path.is_file();
    let directory = !file && path.is_dir();
    cleanup_policy::last_step(end, timed, || {
        if file {
            fs::remove_file(path)
        } else if directory {
            fs::remove_dir_all(path).or_else(|error| {
                if error.kind() != io::ErrorKind::PermissionDenied {
                    return Err(error);
                }
                // Read-only directories (a test fixture's) keep their entries: open them, retry.
                grant_write(path)?;
                // The repair takes its own time: ask again before the second unlink.
                cleanup_policy::in_time(end)?;
                fs::remove_dir_all(path)
            })
        } else {
            Ok(())
        }
    })
}

#[cfg(not(unix))]
fn grant_write(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Add owner write and search permission to `dir` and every real directory below it.
#[cfg(unix)]
fn grant_write(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::symlink_metadata(dir)?.permissions().mode();
    if mode & 0o300 != 0o300 {
        fs::set_permissions(dir, fs::Permissions::from_mode(mode | 0o700))?;
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            grant_write(&entry.path())?;
        }
    }
    Ok(())
}

/// Refuses a path with a mount point at it, beneath it or between `boundary` and it. The mount
/// inventory is read now; one that cannot be read refuses too, so bytes stay when unsure. Only
/// Linux lists mounts, the platform the shared Cargo targets live on.
pub(crate) fn mount_guard(boundary: &Path, path: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    return crate::reap_journal::check_mounts_below(boundary, path);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (boundary, path);
        Ok(())
    }
}

/// The one deletion boundary of Cargo pools and caches. `path` must resolve to a strict
/// descendant of `boundary` (the validated slot or cache, held under its lease) and no mount may
/// lie on the way or inside it. Without `apply` it only runs those checks, so a dry run names the
/// same refusals as the real run. The resolved path is the one removed, never the one asked for.
pub(crate) fn remove_guarded(boundary: &Path, path: &Path, apply: bool) -> io::Result<()> {
    remove_guarded_in(boundary, path, apply, None)
}

fn remove_guarded_in(
    boundary: &Path,
    path: &Path,
    apply: bool,
    state: Option<&Path>,
) -> io::Result<()> {
    let repo = cleanup_policy::enclosing_repo(boundary)?;
    remove_guarded_if(
        boundary,
        path,
        apply,
        (repo, state, "cargo-cache-trim"),
        |_| true,
    )
    .map(drop)
}

/// Revalidate the path, project policy and caller's proof while holding the cleanup lease.
pub(crate) fn remove_guarded_if(
    boundary: &Path,
    path: &Path,
    apply: bool,
    journal: (Option<&Path>, Option<&Path>, &str),
    confirm: impl FnOnce(&Path) -> bool,
) -> io::Result<bool> {
    remove_guarded_until(boundary, path, apply, journal, None, confirm, || true)
}

/// [`remove_guarded_if`] in a cleanup stage that ends at `end`. `last` runs after the last
/// read, directly before the unlink; its refusal or a passed deadline keeps the path.
pub(crate) fn remove_guarded_until(
    boundary: &Path,
    path: &Path,
    apply: bool,
    (repo, state, rule): (Option<&Path>, Option<&Path>, &str),
    end: Option<std::time::Instant>,
    confirm: impl FnOnce(&Path) -> bool,
    last: impl FnOnce() -> bool,
) -> io::Result<bool> {
    let boundary = boundary.canonicalize()?;
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::other("candidate has no parent"));
    };
    let resolved = parent.canonicalize()?.join(name);
    if resolved == boundary || !resolved.starts_with(&boundary) {
        return Err(io::Error::other("candidate outside the trusted slot"));
    }
    mount_guard(&boundary, &resolved)?;
    if !confirm(&resolved) {
        return Ok(false);
    }
    if apply {
        cleanup_policy::remove_until(&resolved, repo, state, rule, end, || {
            remove_path(&resolved, end, last)
        })?;
    } else {
        Policy::load()?.check_until(&resolved, repo, end)?;
    }
    Ok(true)
}

/// Treat open files, working directories, target reservations and unavailable evidence as busy.
pub(crate) fn target_has_no_references(path: &Path) -> bool {
    no_references_except_lease(path, Path::new(""))
}

/// Ignore the lease descriptor the reclaimer holds while checking the enclosing checkout.
pub(crate) fn no_references_except_lease(path: &Path, lease: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        process_inventory(Instant::now() + PROCESS_INVENTORY_BUDGET)
            .is_ok_and(|inventory| inventory.blocking_reason(path, lease, &[]).is_none())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, lease);
        true
    }
}

/// Read process paths and Cargo reservations within the caller's deadline.
#[cfg(target_os = "linux")]
fn process_inventory(deadline: Instant) -> io::Result<HygieneInventory> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(rows) = crate::disk_runtime::test_support::references(deadline) {
        return rows;
    }
    crate::disk_runtime::hygiene_references(deadline)
}

/// Use observable evidence, retrying a failed probe within its original deadline.
#[cfg(unix)]
pub(crate) fn finished_review_target_is_idle(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        let deadline = Instant::now() + PROCESS_INVENTORY_BUDGET;
        process_inventory(deadline)
            .or_else(|error| {
                if Instant::now() < deadline {
                    process_inventory(deadline)
                } else {
                    Err(error)
                }
            })
            .is_ok_and(|inventory| !inventory.blocks(path))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

/// Prove that a disposable target keeps its original directory identity and has no references.
pub(crate) fn original_target_is_idle(path: &Path, original: &fs::Metadata) -> bool {
    same_target_directory(path, original) && target_has_no_references(path)
}

/// Require the directory observed before taking the lease to still hold the same identity.
pub(crate) fn same_target_directory(path: &Path, original: &fs::Metadata) -> bool {
    path.symlink_metadata().is_ok_and(|current| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            current.is_dir() && current.dev() == original.dev() && current.ino() == original.ino()
        }
        #[cfg(not(unix))]
        {
            let _ = original;
            current.is_dir()
        }
    })
}

#[cfg(target_os = "linux")]
pub(crate) use artifact_walk::{stamp, ArtifactWalk};

#[cfg(target_os = "linux")]
mod artifact_walk {
    use super::*;
    use crate::main_target::GitMarkers;
    use std::{collections::HashMap, os::unix::fs::MetadataExt};

    type Stamp = (u64, u64, i64, i64, i64, i64);
    pub(crate) fn stamp(meta: &fs::Metadata) -> Stamp {
        (
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec(),
            meta.mtime(),
            meta.mtime_nsec(),
        )
    }

    #[derive(Default)]
    pub(crate) struct ArtifactWalk {
        dirs: Vec<(fs::ReadDir, GitMarkers)>,
        seen: Vec<(PathBuf, Stamp)>,
        links: HashMap<u64, u64>,
        pub(crate) bytes: u64,
        pub(crate) credit: u64,
        pub(crate) complete: bool,
    }

    impl ArtifactWalk {
        pub(crate) fn close_streams(&mut self) {
            self.dirs.clear();
            self.seen.clear();
        }
        pub(crate) fn root_stamp(&self) -> Option<Stamp> {
            self.seen.first().map(|(_, stamp)| *stamp)
        }

        /// The paths proven to be inside the measured tree.
        pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
            self.seen.iter().map(|(path, _)| path.as_path())
        }

        /// Rename changes the root ctime. Descendant identity and all mtimes must still match.
        pub(crate) fn unchanged_after_rename(
            &self,
            original: &Path,
            parked: &Path,
            room: impl Fn() -> bool,
        ) -> bool {
            self.seen.iter().all(|(path, observed)| {
                if !room() {
                    return false;
                }
                let relative = path.strip_prefix(original).expect("measured below root");
                let current = if relative.as_os_str().is_empty() {
                    parked.to_path_buf()
                } else {
                    parked.join(relative)
                };
                fs::symlink_metadata(current).is_ok_and(|meta| {
                    let found = stamp(&meta);
                    if path == original {
                        (found.0, found.1, found.4, found.5)
                            == (observed.0, observed.1, observed.4, observed.5)
                    } else {
                        found == *observed
                    }
                })
            })
        }

        pub(crate) fn unchanged(&self, room: impl Fn() -> bool) -> Option<bool> {
            for (path, observed) in &self.seen {
                if !room() {
                    return None;
                }
                if !fs::symlink_metadata(path).is_ok_and(|meta| stamp(&meta) == *observed) {
                    return Some(false);
                }
            }
            Some(true)
        }

        /// Advance the bounded ownership, age and project-protection walk by one entry.
        pub(crate) fn step(
            &mut self,
            root: &Path,
            cutoff: Option<SystemTime>,
            dev: u64,
            uid: u32,
            fixtures: bool,
            hand_writer: bool,
        ) -> Result<(), &'static str> {
            let path = if self.seen.is_empty() {
                root.to_path_buf()
            } else {
                loop {
                    let Some((entries, _)) = self.dirs.last_mut() else {
                        self.complete = true;
                        return Ok(());
                    };
                    match entries.next() {
                        Some(Ok(entry)) => break entry.path(),
                        Some(Err(_)) => return Err("probe_unavailable"),
                        None => {
                            self.dirs.pop();
                        }
                    }
                }
            };
            if crate::disk_hygiene::reserved_component(&path) {
                return Err("protected_project");
            }
            let meta = fs::symlink_metadata(&path).map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => "vanished",
                _ => "probe_unavailable",
            })?;
            let kind = meta.file_type();
            if hand_writer && path == root && kind.is_symlink() {
                return Err("symlink");
            }
            if meta.dev() != dev
                || meta.uid() != uid
                || !(kind.is_dir() || kind.is_file() || kind.is_symlink())
            {
                return Err("unsafe");
            }
            if let Some((_, git)) = self.dirs.last_mut() {
                git.observe(path.file_name().unwrap(), kind);
                if git.is_repository() && !fixtures {
                    return Err("unsafe");
                }
            }
            let modified = meta.modified().map_err(|_| "probe_unavailable")?;
            // Test fixtures may carry mtimes far in the future; no live writer makes those.
            let future =
                fixtures && modified > SystemTime::now() + std::time::Duration::from_secs(60);
            if cutoff.is_some_and(|cutoff| modified >= cutoff) && !future {
                return Err("young");
            }
            let bytes = meta.blocks().saturating_mul(512);
            let (first, last) = if !kind.is_dir() && meta.nlink() > 1 {
                let link = self.links.entry(meta.ino()).or_default();
                *link += 1;
                (*link == 1, *link == meta.nlink())
            } else {
                (true, true)
            };
            self.bytes = self.bytes.saturating_add(if first { bytes } else { 0 });
            self.credit = self.credit.saturating_add(if last { bytes } else { 0 });
            self.seen.push((path.clone(), stamp(&meta)));
            if kind.is_dir() {
                let entries = fs::read_dir(path).map_err(|_| "probe_unavailable")?;
                self.dirs.push((entries, GitMarkers::default()));
            }
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
/// Whether the lease record of pool `slot` still keeps it. `lock_held` says that the caller
/// holds the lock of the slot, so no other holder does.
pub(crate) fn hygiene_slot_leased(slot: &Path, state: &Path, lock_held: bool) -> io::Result<bool> {
    use crate::cargo_pool::{lease_file_path, read_slot_record, stale_reason, SlotLeaseRecord};
    let row = read_slot_record(&lease_file_path(slot)?)?;
    // A holder in another process id namespace is alive exactly while it holds the lock,
    // with or without a run record.
    if row.as_ref().is_some_and(SlotLeaseRecord::foreign) {
        return Ok(!lock_held && crate::cargo_cache::try_exclusive_lease(slot)?.is_none());
    }
    Ok(!stale_reason(row.as_ref(), Some(state)))
}

/// A size that cannot be measured is skipped and the run alarms: the totals it feeds are a lower
/// bound, never a complete-looking number.
pub(crate) fn note_incomplete(report: &mut Report, path: &Path, error: &io::Error) {
    report.skipped.push(format!(
        "{} (size unknown: {error}; total incomplete)",
        path.display()
    ));
    report.alarm = true;
}

/// Bytes under `slot`; a missing one holds none.
pub(crate) fn slot_size(slot: &Path) -> io::Result<u64> {
    match scan(slot) {
        Ok((bytes, _)) => Ok(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e),
    }
}

/// Top-level private targets are owned by their runs, even under a legacy primary.
pub(crate) fn slot_entry(entry: &fs::DirEntry) -> io::Result<bool> {
    Ok(
        !crate::cargo_run_target::is_run_target_name(&entry.file_name())
            || !entry.file_type()?.is_dir(),
    )
}

/// Measure only the artifacts that belong to this shared slot.
pub(crate) fn pool_slot_size(slot: &Path) -> io::Result<u64> {
    match crate::disk_hygiene::scan_children_until(slot, &mut |_| true, slot_entry) {
        Ok((bytes, _)) => Ok(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e),
    }
}

/// Bytes `slot` holds that no dry run has projected away yet; `None` once the incompleteness
/// is reported.
fn retained(slot: &Path, report: &mut Report) -> Option<u64> {
    match pool_slot_size(slot) {
        Ok(bytes) => Some(bytes.saturating_sub(report.projected.under(slot))),
        Err(e) => {
            note_incomplete(report, slot, &e);
            None
        }
    }
}

/// Inspect every existing slot name and its associated lock or lease record.
pub(crate) fn validate_mounted_slots(
    pool: &Path,
    check: impl Fn(&Path, bool) -> Result<(), String>,
) -> Result<(), String> {
    use crate::cargo_build_target::UNAVAILABLE;
    let entries = match fs::read_dir(pool) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(UNAVAILABLE.into()),
    };
    for entry in entries {
        let entry = entry.map_err(|_| UNAVAILABLE)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let base = name.split('.').next().unwrap_or_default();
        let base = std::ffi::OsStr::new(base);
        if crate::cargo_pool::pool_slot_name(base)
            || crate::cargo_run_target::is_run_target_name(base)
        {
            if !name.contains('.') {
                check(&entry.path(), true)?;
            } else if name.ends_with(".plangraph-lock") || name.ends_with(".lease.json") {
                check(&entry.path(), false)?;
            }
        }
    }
    Ok(())
}

/// Real directory `slot` of the pool of `primary`: the primary, or a direct `slot-*` child of its
/// pool root, neither a symlink (ancestors may be). `None` when it does not exist.
pub(crate) fn trusted_slot(primary: &Path, slot: &Path) -> io::Result<Option<PathBuf>> {
    let meta = match fs::symlink_metadata(slot) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() {
        return Err(io::Error::other("slot is not a real directory"));
    }
    if slot != primary {
        let root = crate::cargo_pool::pool_root(primary)?;
        let named = slot
            .file_name()
            .is_some_and(crate::cargo_pool::pool_slot_name);
        if slot.parent() != Some(root.as_path()) || !named {
            return Err(io::Error::other("not a direct slot of the pool"));
        }
        if !fs::symlink_metadata(&root)?.is_dir() {
            return Err(io::Error::other("pool root is not a real directory"));
        }
    }
    slot.canonicalize().map(Some)
}

/// Removes (or, in a dry run, projects) `path` through the guard; the bytes it credits, or
/// `None` with the refusal recorded as a skip.
fn evict(
    slot: &Path,
    path: &Path,
    bytes: u64,
    verb: &str,
    (apply, state): (bool, Option<&Path>),
    report: &mut Report,
) -> Option<u64> {
    if let Err(e) = remove_guarded_in(slot, path, apply, state) {
        report.skipped.push(format!("{} ({e})", path.display()));
        return None;
    }
    let credit = if apply {
        report.freed_bytes = report.freed_bytes.saturating_add(bytes);
        bytes
    } else {
        report.projected.project(path, bytes)
    };
    report.actions.push(format!(
        "{}{verb} {} ({bytes}B)",
        if apply { "" } else { "would " },
        path.display()
    ));
    Some(credit)
}

/// `slot` is the canonical, validated slot, held under its lease.
fn trim_slot_to(
    slot: &Path,
    target_bytes: u64,
    apply: bool,
    state: Option<&Path>,
    report: &mut Report,
) -> io::Result<u64> {
    let Some(mut size) = retained(slot, report) else {
        return Ok(0);
    };
    if size <= target_bytes {
        return Ok(size);
    }
    let found = match shared_target::candidates(slot, SystemTime::now()) {
        Ok(found) => found,
        Err(e) => {
            note_incomplete(report, slot, &e);
            return Ok(size);
        }
    };
    for (candidate, bytes) in found {
        if size <= target_bytes {
            break;
        }
        if report.projected.covers(&candidate) {
            continue;
        }
        if let Some(credit) = evict(
            slot,
            &candidate,
            bytes,
            "pool_evict",
            (apply, state),
            report,
        ) {
            size = size.saturating_sub(credit);
        }
    }
    if size <= target_bytes {
        return Ok(size);
    }
    // Remove idle slot profile subdirectories/files oldest-first when unit-level eviction is insufficient.
    let mut entries = vec![];
    match fs::read_dir(slot) {
        Ok(read_dir) => {
            for entry in read_dir {
                let path = match entry
                    .and_then(|entry| slot_entry(&entry).map(|keep| keep.then(|| entry.path())))
                {
                    Ok(Some(path)) => path,
                    Ok(None) => continue,
                    Err(e) => {
                        note_incomplete(report, slot, &e);
                        continue;
                    }
                };
                if path.is_symlink() || report.projected.covers(&path) {
                    continue;
                }
                match scan(&path) {
                    Ok((bytes, modified)) => entries.push((modified, path, bytes)),
                    Err(e) => note_incomplete(report, &path, &e),
                }
            }
        }
        Err(e) => note_incomplete(report, slot, &e),
    }
    entries.sort_by_key(|(modified, _, _)| *modified);
    for (_, path, bytes) in entries {
        if size <= target_bytes {
            break;
        }
        if let Some(credit) = evict(slot, &path, bytes, "pool_trim", (apply, state), report) {
            size = size.saturating_sub(credit);
        }
    }
    Ok(if apply {
        retained(slot, report).unwrap_or(size)
    } else {
        size
    })
}

/// Keep each idle slot under `slot_cap_bytes` and total across `slots` under `N * slot_cap_bytes`.
/// `primary` names the pool the slots must belong to.
pub fn enforce_pool_cap(
    primary: &Path,
    slots: &[PathBuf],
    slot_cap_bytes: u64,
    apply: bool,
    report: &mut Report,
) -> io::Result<u64> {
    let total_cap = slot_cap_bytes.saturating_mul(slots.len() as u64);
    enforce_total(primary, slots, slot_cap_bytes, total_cap, apply, report)
}

/// Review slots are one per seat run, so their count says nothing about how much disk the pool
/// may use: each idle slot stays under `slot_cap_bytes`, and the slots together under a fixed
/// `DEFAULT_POOL_SLOTS * slot_cap_bytes`, however many abandoned ones are lying around. The
/// directories themselves are the launch owner's to remove.
pub fn enforce_review_slots(
    primary: &Path,
    slots: &[PathBuf],
    slot_cap_bytes: u64,
    apply: bool,
    report: &mut Report,
) -> io::Result<u64> {
    let total_cap = slot_cap_bytes.saturating_mul(crate::cargo_pool::DEFAULT_POOL_SLOTS as u64);
    enforce_total(primary, slots, slot_cap_bytes, total_cap, apply, report)
}

/// Admit a writer against the host cap and hold the admission lock through its seed copy.
#[cfg(target_os = "linux")]
pub fn admit_writer(
    pin: &crate::cargo_build_target::Placement,
    state: &Path,
    cap: u64,
) -> io::Result<(crate::cargo_cache::ExclusiveLease, u64)> {
    crate::run::record_io::ensure_private_dir(state)?;
    let guard = try_exclusive_lease(&state.join("cargo-admission"))?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "another Cargo writer is taking a pool target",
        )
    })?;
    pin.revalidate()?;
    let mut primaries = std::collections::BTreeSet::from([pin.primary.clone()]);
    if pin.mount.is_some() {
        primaries.extend(
            crate::cargo_build_target::inventory()
                .0
                .into_iter()
                .map(|root| root.primary),
        );
    }
    let mut targets = Vec::new();
    for primary in &primaries {
        let slots = crate::cargo_pool::try_pool_slots(primary)?;
        let runs = crate::cargo_run_target::run_targets(primary);
        for (path, private) in slots
            .into_iter()
            .map(|p| (p, false))
            .chain(runs.into_iter().map(|p| (p, true)))
        {
            let Some(path) = (if private {
                Some(path)
            } else {
                trusted_slot(primary, &path)?
            }) else {
                continue;
            };
            let (bytes, modified) = if private {
                (
                    slot_size(&path)?,
                    crate::cargo_run_target::last_used(&path)?,
                )
            } else {
                crate::disk_hygiene::scan_children_until(&path, &mut |_| true, slot_entry)?
            };
            targets.push((modified, path, private, bytes));
        }
    }
    let mut total = targets
        .iter()
        .map(|(_, _, _, bytes)| *bytes)
        .fold(0u64, u64::saturating_add);
    targets.sort_by_key(|(modified, _, _, _)| *modified);
    let mut report = Report::default();
    for (_, path, private, bytes) in targets {
        if total < cap {
            break;
        }
        if bytes == 0 {
            continue;
        }
        let Some(_lease) = try_exclusive_lease(&path)? else {
            continue;
        };
        let result = if private {
            crate::cargo_run_target::evict_idle(&path, state)
                .map(|removed| if removed { 0 } else { bytes })
        } else if target_has_no_references(&path) {
            if let Some(_cargo_locks) = crate::cargo_run_target::hold_cargo_locks(&path) {
                trim_slot_to(&path, 0, true, Some(state), &mut report)
            } else {
                Ok(bytes)
            }
        } else {
            Ok(bytes)
        };
        match result {
            Ok(after) if after < bytes => {
                total -= bytes - after;
                eprintln!(
                    "Cargo pool: reclaimed {} bytes under the host cap from {}",
                    bytes - after,
                    path.display()
                );
            }
            Ok(_) => {}
            Err(error) => eprintln!("Cargo pool: kept {}: {error}", path.display()),
        }
    }
    let headroom = cap.checked_sub(total).filter(|&free| free != 0).ok_or_else(|| {
        io::Error::new(io::ErrorKind::StorageFull, format!(
            "Cargo pool capacity: {total} bytes used, {cap} bytes allowed; no eligible idle target can make room{}",
            report.skipped.first().map_or(String::new(), |skip| format!(" ({skip})"))
        ))
    })?;
    Ok((guard, headroom))
}

fn enforce_total(
    primary: &Path,
    slots: &[PathBuf],
    slot_cap_bytes: u64,
    total_cap: u64,
    apply: bool,
    report: &mut Report,
) -> io::Result<u64> {
    let mut sizes = vec![0u64; slots.len()];
    let mut idle_flags = vec![false; slots.len()];
    let mut canonical = vec![PathBuf::new(); slots.len()];
    for (idx, slot) in slots.iter().enumerate() {
        match trusted_slot(primary, slot) {
            Ok(Some(path)) => canonical[idx] = path,
            Ok(None) => continue,
            Err(e) => {
                report
                    .skipped
                    .push(format!("{} (untrusted slot: {e})", slot.display()));
                continue;
            }
        }
        let Some(_lease) = try_exclusive_lease(slot)? else {
            sizes[idx] = retained(&canonical[idx], report).unwrap_or(0);
            if sizes[idx] > slot_cap_bytes {
                report.skipped.push(format!("{} (leased)", slot.display()));
            }
            continue;
        };
        idle_flags[idx] = true;
        sizes[idx] = trim_slot_to(&canonical[idx], slot_cap_bytes, apply, None, report)?;
    }

    let mut total: u64 = sizes.iter().sum();
    if total > total_cap {
        let mut idle_order: Vec<usize> = (0..slots.len())
            .filter(|&i| idle_flags[i] && sizes[i] > 0)
            .collect();
        idle_order.sort_by(|&a, &b| sizes[b].cmp(&sizes[a]));
        for idx in idle_order {
            if total <= total_cap {
                break;
            }
            let Some(_lease) = try_exclusive_lease(&slots[idx])? else {
                continue;
            };
            let excess = total - total_cap;
            let desired = sizes[idx].saturating_sub(excess);
            let after = trim_slot_to(&canonical[idx], desired, apply, None, report)?;
            total = total.saturating_sub(sizes[idx].saturating_sub(after));
            sizes[idx] = after;
        }
    }
    Ok(total)
}

#[cfg(test)]
#[path = "cargo_pool_trim_tests.rs"]
mod tests;
