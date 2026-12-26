//! Local host maintenance commands.
use pg_worker_core::cargo_build_target;
use pg_worker_core::{
    cargo_cache, cargo_size, cargo_size::Reading, cleanup_policy, disk_hygiene::Report,
    disk_runtime,
};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const WSL_GUARD_USAGE: &str = "Usage: pg-spawnd host wsl-cache-guard [--min-free-mb N]";
const HOST_USAGE: &str = "Usage: pg-spawnd host <work-disk|build-target|startup-writability|post-run-cargo|cargo-size|wsl-cache-guard|check-spawn-host|keeper-load>";

pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let line = match args.as_slice() {
        ["check-spawn-host", name] => {
            if name.trim().is_empty() {
                return Err("host must be a nonempty string".into());
            }
            serde_json::to_string(&pg_spawnd::host_policy::named_spawn_refusal(name))
                .map_err(|error| error.to_string())?
        }
        ["keeper-load"] => keeper_load(Path::new("/proc"), None)?,
        ["keeper-load", "--proc", root] => keeper_load(Path::new(root), None)?,
        ["work-disk"] => {
            let (root, _) = pg_worker_core::work_disks::worktree_disk()
                .map_err(|error| error.to_string())?
                .ok_or("disk_low: no worktree mounts configured")?;
            let path = root.to_str().ok_or("worktree root is not UTF-8")?;
            serde_json::to_string(path).map_err(|error| error.to_string())?
        }
        ["build-target"] | ["build-target", "--pin"] => {
            let placement = if args.len() == 2 {
                let pin = cargo_build_target::inherited_pin()
                    .map_err(|e| e.to_string())?
                    .ok_or("disk_low: invalid admitted cargo target")?;
                pin.revalidate().map_err(|e| e.to_string())?;
                pin
            } else {
                cargo_build_target::preview().map_err(|e| e.to_string())?
            };
            serde_json::to_string(&placement).map_err(|e| e.to_string())?
        }
        ["startup-writability"] => startup_writability(None),
        ["startup-writability", "--state", state] => startup_writability(Some(state)),
        ["build-target", "--inventory"] => {
            let (mounts, skipped) = cargo_build_target::inventory();
            let shared = cargo_cache::shared_cache_roots().map_err(|e| e.to_string())?;
            let home = std::env::var_os("HOME").ok_or("HOME required for inventory")?;
            let fallback = cargo_cache::review_fallback_primary(&shared[0], Path::new(&home));
            serde_json::json!({"shared": shared, "review_fallback": fallback, "mounts": mounts, "skipped": skipped}).to_string()
        }
        ["post-run-cargo"] => {
            let report = post_run_cargo().map_err(|e| e.to_string())?;
            serde_json::to_string(&report).map_err(|error| error.to_string())?
        }
        ["cargo-size", target] => match cargo_size_bytes(Path::new(target)) {
            Ok(line) => line,
            // The launcher reads a refusal here and leaves stderr to the start's log.
            Err(reason) => {
                writeln!(out, "{reason}").map_err(|error| error.to_string())?;
                return Err(reason);
            }
        },
        ["wsl-cache-guard", "--help" | "-h"] => WSL_GUARD_USAGE.into(),
        ["wsl-cache-guard"] => wsl_guard(pg_worker_core::wsl::CACHE_GUARD_FLOOR_MB)?,
        ["wsl-cache-guard", "--min-free-mb", value] => {
            let min = value
                .parse::<u64>()
                .ok()
                .filter(|&min| min > 0)
                .ok_or("--min-free-mb requires a positive integer")?;
            wsl_guard(min)?
        }
        ["wsl-cache-guard", ..] => return Err(WSL_GUARD_USAGE.into()),
        _ => return Err(HOST_USAGE.into()),
    };
    writeln!(out, "{line}").map_err(|error| error.to_string())
}

/// The bytes spawn admission counts for `target`; a refusal starts with `disk_low:`. A target
/// without a recent measurement counts nothing: its start is decided by the disk floor.
fn cargo_size_bytes(target: &Path) -> Result<String, String> {
    let refused = |error: io::Error| format!("disk_low: {error}");
    let state = cleanup_policy::site_state().map_err(refused)?;
    let started = Instant::now();
    let reading = cargo_size::size(&state, target, cargo_size::LIMIT).map_err(refused)?;
    let shown = target.display();
    let bytes = match reading {
        Reading::Absent => 0,
        Reading::Walked(bytes) => {
            let took = started.elapsed().as_secs_f64();
            eprintln!("disk check: size walk under the trim lease took {took:.1} s for {shown}");
            bytes
        }
        Reading::Stored { bytes, age } => {
            eprintln!("disk check: size reading from a stored measurement {age} s old for {shown}");
            bytes
        }
        Reading::Unmeasured => {
            eprintln!(
                "disk check: cargo target size of {shown} is unmeasured; the disk floor decides"
            );
            0
        }
    };
    Ok(bytes.to_string())
}

fn startup_writability(state: Option<&str>) -> String {
    let run_root_ok = crate::state::resolve_state(state, |key| std::env::var_os(key))
        .is_ok_and(|root| probe_directory(&root).is_ok());
    let target_dir_ok = cargo_build_target::preview_child()
        .is_ok_and(|placement| probe_directory(&placement.primary).is_ok());
    serde_json::json!({"run_root_ok": run_root_ok, "target_dir_ok": target_dir_ok}).to_string()
}

fn probe_directory(target: &Path) -> io::Result<()> {
    // Startup can create missing directories. Check the closest existing parent
    // without creating the cache or following a broken symlink to a different filesystem.
    let target = std::path::absolute(target)?;
    for directory in target.ancestors() {
        match fs::symlink_metadata(directory) {
            Ok(_) => return tempfile::NamedTempFile::new_in(directory)?.close(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no existing directory parent",
    ))
}

/// The keeper host's refusal of a new seat or build, or an empty line. `state` is the daemon's
/// state directory; without one it is resolved from the environment.
pub(crate) fn keeper_load(proc_root: &Path, state: Option<&Path>) -> Result<String, String> {
    use pg_worker_core::{host_projection::config_dir, keeper_load};
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or("keeper_load_unknown: HOME is not set")?;
    let home = Path::new(&home);
    let state = match state {
        Some(state) => state.to_owned(),
        None => crate::state::resolve_state(None, |key| std::env::var_os(key))
            .map_err(|error| format!("keeper_load_unknown: {error}"))?,
    };
    let places = keeper_load::Places {
        config: &config_dir(home),
        home,
        state: &state,
        proc_root,
    };
    let configured = match std::env::var("PG_HOST_ROLES") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("keeper_load_unknown: PG_HOST_ROLES is not text".into())
        }
    };
    Ok(keeper_load::refusal(&places, configured.as_deref()).unwrap_or_default())
}

/// Read the daemon's role and load at each admission boundary.
pub(crate) fn keeper_start_refusal(state: &Path) -> Option<String> {
    let proc = std::env::var_os("PG_SPAWND_KEEPER_PROC_ROOT").map_or_else(
        || std::path::PathBuf::from("/proc"),
        std::path::PathBuf::from,
    );
    let reason = keeper_load(&proc, Some(state)).unwrap_or_else(|reason| reason);
    (!reason.is_empty()).then_some(reason)
}

/// Recheck the host immediately before starting a child, after any queue or retry wait.
pub(crate) struct KeeperCheckedLauncher(pub(crate) std::path::PathBuf);

impl pg_worker_core::run::group::Launcher for KeeperCheckedLauncher {
    /// Preserve the confined launcher's fleet-share admission check.
    fn refusal(&self, confinement: &pg_worker_core::run::group::Confinement) -> Option<String> {
        pg_worker_core::run::group::SystemLauncher.refusal(confinement)
    }

    /// Sample Keeper load before every physical launch, including replacement attempts.
    fn launch(
        &self,
        unit: &str,
        spec: &pg_worker_core::run::group::LaunchSpec<'_>,
        confinement: &pg_worker_core::run::group::Confinement,
        limits: &pg_worker_core::run::group::RunLimits,
    ) -> Result<pg_worker_core::run::group::Grouped, pg_worker_core::run::group::LaunchError> {
        use pg_worker_core::run::group::{LaunchError, SystemLauncher};
        if let Some(reason) = keeper_start_refusal(&self.0) {
            return Err(LaunchError::Refused(reason));
        }
        SystemLauncher.launch(unit, spec, confinement, limits)
    }
}

fn post_run_cargo() -> io::Result<Report> {
    use cargo_build_target::Placement;
    let cwd = std::env::current_dir()?;
    if let Some(pin) = cargo_build_target::inherited_pin()? {
        return disk_runtime::post_run_cargo(&cwd, &pin);
    }
    let (mounts, skipped) = cargo_build_target::inventory();
    let mut shared = cargo_cache::shared_cache_roots()?;
    for mount in mounts
        .iter()
        .map(|row| &row.mount)
        .chain(skipped.iter().map(|row| &row.mount))
    {
        shared.retain(|path| !cargo_cache::under_roots(path, &[mount]));
    }
    let mut report = Report::default();
    for row in skipped {
        let (mount, reason) = (row.mount.display(), row.reason.unwrap_or_default());
        report.skipped.push(format!("{mount}: {reason}"));
    }
    let mut targets: Vec<_> = shared.into_iter().map(Placement::legacy).collect();
    for row in mounts {
        if !row.writable {
            let mount = row.mount.display();
            report
                .skipped
                .push(format!("{mount}: work mount is not writable"));
            continue;
        }
        targets.push(Placement {
            mount: Some(row.mount),
            device: Some(row.device),
            inode: Some(row.inode),
            free_bytes: Some(0),
            total_bytes: Some(0),
            samples: Some(vec![]),
            ..Placement::legacy(row.primary)
        });
    }
    let mut seen = std::collections::HashSet::new();
    for pin in targets {
        let path = &pin.primary;
        let key = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            continue;
        }
        match disk_runtime::post_run_cargo(&cwd, &pin) {
            Ok(row) => {
                report.freed_bytes = report.freed_bytes.saturating_add(row.freed_bytes);
                report.actions.extend(row.actions);
                report.skipped.extend(row.skipped);
            }
            Err(error) => report
                .skipped
                .push(format!("{}: {error}", pin.primary.display())),
        }
    }
    Ok(report)
}

fn windows_free_mb() -> io::Result<u64> {
    let powershell =
        Path::new("/mnt/c/Windows/System32").join("WindowsPowerShell/v1.0/powershell.exe");
    let bytes = pg_worker_core::host_command::output(
        Command::new(powershell).args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance -ClassName Win32_OperatingSystem -ErrorAction Stop).FreePhysicalMemory",
        ]),
        Duration::from_secs(20),
    )?;
    let kb = std::str::from_utf8(&bytes)
        .map_err(io::Error::other)?
        .trim()
        .parse::<u64>()
        .map_err(io::Error::other)?;
    Ok(kb / 1024)
}

fn drop_page_cache() -> io::Result<()> {
    pg_worker_core::host_command::output(
        &mut Command::new("/usr/bin/sync"),
        Duration::from_secs(60),
    )?;
    fs::OpenOptions::new()
        .write(true)
        .open("/proc/sys/vm/drop_caches")?
        .write_all(b"1\n")
}

fn wsl_guard(min: u64) -> Result<String, String> {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    if !pg_worker_core::wsl::is_wsl(&release) {
        return Ok("wsl-cache-guard status=skipped reason=not-wsl".into());
    }
    reclaim(min, windows_free_mb, drop_page_cache)
        .map_err(|error| format!("wsl-cache-guard drop-caches failed: {error}"))
}

fn reclaim(
    min: u64,
    mut memory: impl FnMut() -> io::Result<u64>,
    drop: impl FnOnce() -> io::Result<()>,
) -> io::Result<String> {
    let before = match memory() {
        Ok(before) => before,
        Err(error) => {
            return Ok(format!(
                "wsl-cache-guard status=skipped reason=interop-unavailable error={error}"
            ));
        }
    };
    if before >= min {
        return Ok(format!(
            "wsl-cache-guard status=healthy before_free_mb={before} min_free_mb={min}"
        ));
    }
    drop().map_err(|error| io::Error::other(format!("before_free_mb={before}: {error}")))?;
    let after = match memory() {
        Ok(after) => format!("after_free_mb={after}"),
        Err(error) => format!("after_free_mb=unknown reason=interop-unavailable error={error}"),
    };
    Ok(format!("wsl-cache-guard status=dropped-page-cache before_free_mb={before} min_free_mb={min} {after}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_guard_skips_failed_interop_and_honors_the_floor() {
        let never = || panic!("page cache should not be dropped");
        let result = reclaim(20, || Err(io::Error::other("fixture unavailable")), never).unwrap();
        assert!(result.contains("reason=interop-unavailable"), "{result}");
        let result = reclaim(20, || Ok(20), never).unwrap();
        assert!(result.contains("status=healthy"), "{result}");
    }

    #[test]
    fn cache_guard_resamples_after_dropping_only_below_the_floor() {
        let mut samples = [19, 32].into_iter();
        let called = std::cell::Cell::new(false);
        let result = reclaim(
            20,
            || {
                let sample = samples.next().unwrap();
                assert_eq!(called.get(), sample == 32);
                Ok(sample)
            },
            || {
                called.set(true);
                Ok(())
            },
        )
        .unwrap();
        assert!(
            result.contains("before_free_mb=19 min_free_mb=20 after_free_mb=32"),
            "{result}"
        );
    }
}
