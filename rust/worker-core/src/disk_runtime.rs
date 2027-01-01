//! Disk sampling and shared rebuildable-cache cleanup for Linux worker hosts.
use crate::disk_hygiene::{Guards, Report};
use crate::run::record_io;
use std::{
    fs, io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "cargo_lock_holders.rs"]
pub(crate) mod cargo_lock_holders;

/// The processes that hold the lease of `target`, for a message that names them.
pub fn lease_holder(target: &std::path::Path) -> String {
    cargo_lock_holders::preflight_refusal(target)
}

/// The holder of a busy Cargo target and how long it has held it, for one line of a waiting run.
pub fn lease_holder_line(target: &std::path::Path) -> String {
    let age = cargo_lock_holders::holder_age(target);
    let holder = cargo_lock_holders::preflight_refusal(target);
    if age.is_empty() {
        holder
    } else {
        format!("{holder} {age}")
    }
}

/// Atomically persist `disk-hygiene.json` and append a row to `disk-hygiene.ndjson`.
pub fn write_hygiene_report(state: &Path, report: &serde_json::Value) -> io::Result<Vec<u8>> {
    let mut report = report.clone();
    if report.get("ts").is_none_or(serde_json::Value::is_null) {
        report["ts"] = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs()
            .into();
    }
    let bytes = serde_json::to_vec(&report)?;
    record_io::atomic_write_private(&state.join("disk-hygiene.json"), &bytes)?;
    let mut line = bytes.clone();
    line.push(b'\n');
    append_journal(state, &line)?;
    Ok(bytes)
}

/// Append one row on its own line. A full journal first takes its one old name, so no row of
/// another writer is rewritten away; readers read both files.
pub(crate) fn append_journal(state: &Path, row: &[u8]) -> io::Result<()> {
    let journal = state.join("disk-hygiene.ndjson");
    // One rotation at a time. A writer that finds the disk state lease held only appends.
    let lease = crate::cargo_cache::try_exclusive_lease(&state.join("disk-watermarks.json"))?;
    let len = fs::metadata(&journal).map_or(0, |meta| meta.len());
    if lease.is_some() && len > 0 && len + row.len() as u64 > 50_000_000 {
        fs::rename(&journal, state.join("disk-hygiene.ndjson.1"))?;
    }
    record_io::append_private_whole(&journal, row)
}

/// The line a host's journal gets for a persisted report: counts, and the file with the paths.
pub fn hygiene_summary(state: &Path, report: &[u8]) -> io::Result<String> {
    let row: serde_json::Value = serde_json::from_slice(report)?;
    let file = state.join("disk-hygiene.json");
    let mut line = serde_json::json!({"report": file.to_string_lossy()});
    for key in "started_at dry_run freed_bytes would_free_bytes error".split(' ') {
        line[key] = row[key].clone();
    }
    for key in ["actions", "skipped", "kept"] {
        line[key] = row[key].as_array().map_or(0, Vec::len).into();
    }
    if let Some(failures) = row["outer_drive_probe_failures"].as_array() {
        let mounts: Vec<_> = failures.iter().map(|failure| &failure["mount"]).collect();
        line["outer_drive_probe_failures"] = serde_json::json!(mounts);
    }
    Ok(line.to_string())
}

#[cfg(target_os = "linux")]
impl crate::disk_hygiene::HygieneReport {
    pub fn sync_timing(&mut self, budget: &crate::disk_hygiene::Budget<'_>) {
        self.time_to_first_removal = budget
            .first_removal
            .get()
            .map(|at| at.duration_since(budget.start).as_secs_f64());
        self.first_removal_deadline_missed &= self
            .time_to_first_removal
            .is_none_or(|elapsed| elapsed > budget.first_for.as_secs_f64());
    }

    pub fn sample_devices(&mut self, sample: impl Fn(&Path) -> io::Result<u64>) {
        let ids: Vec<_> = self.devices.keys().copied().collect();
        for device in ids {
            let now = UNIX_EPOCH.elapsed().unwrap_or_default();
            self.sample_end(device, sample(&self.devices[&device].root), now.as_secs());
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DiskSpace {
    pub free: u64,
    pub total: u64,
}

impl DiskSpace {
    /// Require a possible filesystem size before making a cleanup decision.
    pub fn validate(self) -> io::Result<Self> {
        if self.total == 0 || self.free > self.total {
            return Err(io::Error::other("invalid drive size"));
        }
        Ok(self)
    }

    pub fn meets_floor(self, min_bytes: u64, min_percent: u8) -> bool {
        self.total > 0 && self.free >= self.required_free(min_bytes, min_percent)
    }
}

pub fn disk_usage(path: &Path) -> io::Result<u64> {
    Ok(disk_space(path)?.free)
}

#[cfg(target_os = "linux")]
pub(crate) fn fd_path(dir: &fs::File) -> std::path::PathBuf {
    use std::os::fd::AsRawFd;
    std::path::PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

#[cfg(target_os = "linux")]
pub(crate) fn anchored_slot(parent: Option<&fs::File>, slot: &Path) -> Option<std::path::PathBuf> {
    parent.and_then(|fd| slot.file_name().map(|name| fd_path(fd).join(name)))
}

#[cfg(target_os = "linux")]
pub(crate) fn create_dir_at(parent: &fs::File, name: &std::ffi::OsStr) -> io::Result<fs::File> {
    use std::os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    };
    let c_name = std::ffi::CString::new(name.as_bytes())?;
    // SAFETY: c_name is a single terminated component and parent holds the directory open.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), c_name.as_ptr(), 0o777) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(fd_path(parent).join(name))
}

/// No subprocess (in particular no unbounded df invocation).
#[cfg(unix)]
pub fn disk_space(path: &Path) -> io::Result<DiskSpace> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is terminated and stat points to writable storage.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful statvfs initialized stat.
    let stat = unsafe { stat.assume_init() };
    let bytes = |blocks| {
        u64::try_from((blocks as u128) * (stat.f_frsize as u128))
            .map_err(|_| io::Error::other("invalid drive size"))
    };
    Ok(DiskSpace {
        free: bytes(stat.f_bavail)?,
        total: bytes(stat.f_blocks)?,
    })
}
#[cfg(windows)]
pub use crate::disk_runtime_windows::disk_space;

#[cfg(not(any(unix, windows)))]
pub fn disk_space(_: &Path) -> io::Result<DiskSpace> {
    Err(io::Error::other("disk hygiene requires a Unix host"))
}

#[path = "disk_runtime_cwds.rs"]
mod cwds;
#[cfg(test)]
use cwds::scan_process_paths;
pub use cwds::{
    observable_process_paths, process_references, process_references_direct, processes,
};
#[cfg(target_os = "linux")]
use cwds::{process_dirs, process_reader, process_reader_command, reader_only, BUILD_TOOLS};

#[cfg(target_os = "linux")]
pub use hygiene::{
    hygiene_cleanup_references, hygiene_cleanup_references_from, hygiene_references,
    hygiene_references_direct, read_hygiene_processes,
};
#[cfg(target_os = "linux")]
pub(crate) use hygiene::{process_stat, with_cleanup_fds, ProcStat};

#[cfg(target_os = "linux")]
#[path = "disk_runtime_inventory.rs"]
mod hygiene;

#[path = "disk_runtime_stale.rs"]
mod stale;

#[cfg(any(test, feature = "test-support"))]
#[path = "disk_runtime_test_support.rs"]
pub mod test_support;

/// Whether an error says that the process or file is gone; `/proc` reads answer ESRCH for a
/// process that ended after its file was opened.
pub(crate) fn vanished(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}
pub fn shared_cache(
    path: &Path,
    guards: &Guards,
    building: bool,
    apply: bool,
    report: &mut Report,
) -> io::Result<()> {
    shared_cache_capped(path, guards, building, 0, true, apply, report)
}

/// Best-effort cap enforcement after a train check or writer has released its build lease.
pub fn post_run_cargo(
    checkout: &Path,
    pin: &crate::cargo_build_target::Placement,
) -> io::Result<Report> {
    reclaim_admitted_target(
        checkout,
        pin,
        crate::cargo_pool::configured_cap_bytes(),
        AdmittedTrim::Routine,
    )
}

#[derive(Clone, Copy)]
enum AdmittedTrim {
    Routine,
    PrePush,
}

/// Reclaim the pinned target under the policy of its caller.
fn reclaim_admitted_target(
    checkout: &Path,
    pin: &crate::cargo_build_target::Placement,
    cap: u64,
    trim: AdmittedTrim,
) -> io::Result<Report> {
    #[cfg(target_os = "linux")]
    let _mount = crate::cargo_cache::BuildMount::open(pin)?;
    #[cfg(not(target_os = "linux"))]
    pin.revalidate()?;
    post_run_cargo_using(
        checkout,
        &pin.primary,
        cap,
        trim,
        host_cache_busy(process_references),
    )
}

/// Bring the admitted target below the push cap in the host namespace before invoking Git.
pub fn pre_push_cargo(
    checkout: &Path,
    pin: &crate::cargo_build_target::Placement,
) -> io::Result<()> {
    pre_push_cargo_with_cap(checkout, pin, crate::cargo_pool::configured_cap_bytes())
}

/// Check the admitted slot against the given cap, reclaiming shared output if needed.
fn pre_push_cargo_with_cap(
    checkout: &Path,
    pin: &crate::cargo_build_target::Placement,
    cap: u64,
) -> io::Result<()> {
    pin.revalidate()?;
    let target = &pin.primary;
    let measure = || crate::cargo_pool_trim::pool_slot_size(target);
    if measure()? < cap {
        return Ok(());
    }
    let report = reclaim_admitted_target(checkout, pin, cap, AdmittedTrim::PrePush)?;
    let bytes = measure()?;
    if bytes < cap {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "cargo_target_cap: {} has {bytes} bytes (cap {cap}); {}",
        target.display(),
        if report.skipped.is_empty() {
            "no eligible Cargo output remains to reclaim".to_owned()
        } else {
            report.skipped.join("; ")
        }
    )))
}

/// Run the shared target cap pass with the caller's scoped busy check.
fn post_run_cargo_using(
    checkout: &Path,
    target: &Path,
    cap: u64,
    trim: AdmittedTrim,
    busy: impl FnMut(&Path) -> io::Result<bool>,
) -> io::Result<Report> {
    if crate::cleanup_policy::Policy::load()?.protects_repo(checkout)? {
        let mut report = Report::default();
        report
            .skipped
            .push(format!("{} (protected project)", checkout.display()));
        return Ok(report);
    }
    let guards = Guards {
        pinned: vec![checkout.canonicalize()?],
        live: vec![],
    };
    let mut report = Report::default();
    let (variant_cap, require_cargo_output) = match trim {
        AdmittedTrim::Routine => (cap, false),
        // Push admission requires space strictly below the cap.
        AdmittedTrim::PrePush => (crate::cargo_pool::watermark_bytes(cap), true),
    };
    shared_cache_levels(
        target,
        &guards,
        false,
        (variant_cap, cap),
        require_cargo_output,
        false,
        true,
        &mut report,
        busy,
    )?;
    stale::trim_unused_with(
        target,
        &guards,
        cap,
        false,
        true,
        require_cargo_output,
        &mut |_| {},
        &mut report,
    )?;
    Ok(report)
}
/// Above the cap, reclaim oldest idle candidates even without disk pressure.
#[allow(clippy::too_many_arguments)]
pub fn shared_cache_capped(
    path: &Path,
    guards: &Guards,
    building: bool,
    cap: u64,
    pressure: bool,
    apply: bool,
    report: &mut Report,
) -> io::Result<()> {
    shared_cache_using(
        path, guards, building, cap, pressure, apply, report, processes,
    )?;
    stale::trim_unused(path, guards, cap, pressure, apply, report)
}
/// Preserve the host-wide build guard and references inside the target for synchronous trimming.
fn host_cache_busy(
    mut process_reader: impl FnMut() -> io::Result<(Vec<std::path::PathBuf>, bool)>,
) -> impl FnMut(&Path) -> io::Result<bool> {
    move |scope| {
        let (paths, building) = process_reader()?;
        Ok(building || paths.iter().any(|path| path.starts_with(scope)))
    }
}

/// Trim the shared cache with the host-wide build and process-reference checks.
#[allow(clippy::too_many_arguments)]
fn shared_cache_using(
    path: &Path,
    guards: &Guards,
    building: bool,
    cap: u64,
    pressure: bool,
    apply: bool,
    report: &mut Report,
    process_reader: impl FnMut() -> io::Result<(Vec<std::path::PathBuf>, bool)>,
) -> io::Result<()> {
    shared_cache_levels(
        path,
        guards,
        building,
        (cap, cap),
        false,
        pressure,
        apply,
        report,
        host_cache_busy(process_reader),
    )
}

/// `levels` = (stale build variants go until the target is under .0, whole debug profiles only above .1).
#[allow(clippy::too_many_arguments)]
fn shared_cache_levels(
    path: &Path,
    guards: &Guards,
    building: bool,
    (variant_cap, cap): (u64, u64),
    require_cargo_output: bool,
    pressure: bool,
    apply: bool,
    report: &mut Report,
    mut busy: impl FnMut(&Path) -> io::Result<bool>,
) -> io::Result<()> {
    if building {
        return Ok(());
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(io::Error::other("unsafe shared cache"));
    }
    #[cfg(unix)]
    if !crate::private_targets::owned(path)? {
        return Err(io::Error::other("shared cache has a different owner"));
    }
    let canonical = path.canonicalize()?;
    if guards.protects(path) || guards.protects(&canonical) {
        return Ok(());
    }
    // Hold the sibling lease through every scan, process probe and deletion.
    // See the cross-language contract in spawner-disk-admission.md.
    let Some(_lease) = crate::cargo_cache::try_exclusive_lease(path)? else {
        let reason = if require_cargo_output {
            cargo_lock_holders::preflight_refusal(path)
        } else {
            "cache lease held".to_owned()
        };
        report.skipped.push(format!("{}: {reason}", path.display()));
        return Ok(());
    };
    match fs::symlink_metadata(canonical.join(".git")) {
        Ok(_) => {
            report
                .skipped
                .push(format!("{}: contains .git", canonical.display()));
            return Ok(());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if require_cargo_output && !crate::shared_target::cargo_output(&canonical) {
        report.skipped.push(format!(
            "{}: not an identified Cargo target",
            canonical.display()
        ));
        return Ok(());
    }
    if busy(&canonical)? {
        report.skipped.push(format!(
            "{}: active build or process reference",
            canonical.display()
        ));
        return Ok(());
    }
    // Sizes, candidates and removals all use the canonical path, the key of the dry-run projection.
    let mut bytes = match crate::cargo_pool_trim::pool_slot_size(&canonical) {
        Ok(bytes) if !apply => bytes.saturating_sub(report.projected.under(&canonical)),
        Ok(bytes) => bytes,
        Err(e) => {
            crate::cargo_pool_trim::note_incomplete(report, &canonical, &e);
            return Ok(());
        }
    };
    if !pressure && bytes <= variant_cap.min(cap) {
        return Ok(());
    }
    let candidates =
        match crate::shared_target::candidates(&canonical, std::time::SystemTime::now()) {
            Ok(candidates) => candidates,
            Err(e) => {
                crate::cargo_pool_trim::note_incomplete(report, &canonical, &e);
                return Ok(());
            }
        };
    for (candidate, size) in candidates {
        if !pressure && bytes <= variant_cap {
            break;
        }
        if guards.protects(&candidate) || (!apply && report.projected.covers(&candidate)) {
            continue;
        }
        // Recheck eligibility before the final process probe, so a potentially
        // expensive filesystem scan never separates that probe from removal.
        if apply
            && !crate::shared_target::candidates(&canonical, std::time::SystemTime::now())?
                .iter()
                .any(|(p, _)| p == &candidate)
        {
            continue;
        }
        if busy(&canonical)? {
            return Ok(());
        }
        if let Some(credit) = remove_cache_entry(&canonical, &candidate, size, apply, report) {
            bytes = bytes.saturating_sub(credit);
        }
    }
    if bytes > cap {
        let profiles = match crate::shared_target::debug_profiles(&canonical) {
            Ok(profiles) => profiles,
            Err(e) => {
                crate::cargo_pool_trim::note_incomplete(report, &canonical, &e);
                return Ok(());
            }
        };
        for (profile, size) in profiles {
            if bytes <= cap {
                break;
            }
            if guards.protects(&profile) || (!apply && report.projected.covers(&profile)) {
                continue;
            }
            if busy(&canonical)? {
                return Ok(());
            }
            if let Some(credit) = remove_cache_entry(&canonical, &profile, size, apply, report) {
                bytes = bytes.saturating_sub(credit);
            }
        }
    }
    Ok(())
}

/// One removal of the shared cache, per unit or per whole profile, through the shared guard
/// (the cache lease is held): a refusal is a skip in a dry run as in a real one. Returns the
/// bytes credited.
fn remove_cache_entry(
    cache: &Path,
    entry: &Path,
    size: u64,
    apply: bool,
    report: &mut Report,
) -> Option<u64> {
    if let Err(e) = crate::cargo_pool_trim::remove_guarded(cache, entry, apply) {
        report.skipped.push(format!("{} ({e})", entry.display()));
        return None;
    }
    let credit = if apply {
        report.freed_bytes = report.freed_bytes.saturating_add(size);
        size
    } else {
        report.projected.project(entry, size)
    };
    report.actions.push(format!(
        "{} {} bytes={size}",
        if apply { "removed" } else { "would-remove" },
        entry.display()
    ));
    Some(credit)
}

#[cfg(all(test, target_os = "linux"))]
#[path = "disk_runtime_fallback_tests.rs"]
mod fallback_tests;
#[cfg(all(test, target_os = "linux"))]
#[path = "cargo_lease_child_tests.rs"]
mod lease_child_tests;
#[cfg(all(test, target_os = "linux"))]
#[path = "disk_runtime_stale_tests.rs"]
mod stale_tests;
#[cfg(test)]
#[path = "disk_runtime_tests.rs"]
mod tests;
