//! The WSL executable handler shared by setup and read-only host diagnostics.
use super::Mode;
use std::fs;
use std::io;
use std::path::Path;

pub(crate) const COMPONENT: &str = "wsl-interop";
const ENTRY: &str = "WSLInterop";
const RULE: &str = ":WSLInterop:M::MZ::/init:PF\n";
const RULE_FILE: &str = "WSLInterop.conf";
const REPAIR: &str = r#"sudo "$(command -v plangraph)" setup apply --component wsl-interop"#;
const BINFMT: &str = "/proc/sys/fs/binfmt_misc";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Status {
    NotNeeded,
    Missing,
    Wrong,
    Good,
    Unreadable,
}

impl Status {
    /// State of the handler in setup and operator reports.
    fn label(self) -> &'static str {
        match self {
            Self::NotNeeded => "not needed",
            Self::Missing => "missing",
            Self::Wrong => "wrong",
            Self::Good => "good",
            Self::Unreadable => "unreadable",
        }
    }

    /// Name the computer and the single setup command for a handler fault.
    pub(crate) fn diagnostic(self, host: &str) -> Option<String> {
        let host = host.split_whitespace().collect::<Vec<_>>().join(" ");
        (!matches!(self, Self::Good | Self::NotNeeded))
            .then(|| format!("{host} {ENTRY} {}. Run {REPAIR}", self.label()))
    }
}

/// WSL identifies itself in the kernel version even in services without session variables.
pub(crate) fn is_wsl(version: &str, interop: Option<&str>) -> bool {
    interop.is_some_and(|value| !value.is_empty())
        || version.to_ascii_lowercase().contains("microsoft")
}

/// Detect WSL in the local process without requiring its interop socket to be present.
fn applicable() -> io::Result<bool> {
    if !cfg!(target_os = "linux") {
        return Ok(false);
    }
    let interop = std::env::var("WSL_INTEROP").ok();
    if is_wsl("", interop.as_deref()) {
        return Ok(true);
    }
    fs::read_to_string("/proc/version").map(|version| is_wsl(&version, None))
}

/// Read the local kernel handler without changing either the registration or its rule.
pub(crate) fn current() -> Status {
    match applicable() {
        Ok(true) => inspect(Path::new(BINFMT)),
        Ok(false) => Status::NotNeeded,
        Err(_) => Status::Unreadable,
    }
}

/// Inspect the kernel's effective handler, including the filesystem-wide enable switch.
fn inspect(binfmt: &Path) -> Status {
    let entry = match fs::read_to_string(binfmt.join(ENTRY)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Status::Missing,
        Ok(entry) => entry,
        _ => return Status::Unreadable,
    };
    let enabled = match enabled(binfmt) {
        Ok(enabled) => enabled,
        Err(_) => return Status::Unreadable,
    };
    let mut lines = entry.lines();
    let matches = lines.by_ref().take(5).eq([
        "enabled",
        "interpreter /init",
        "flags: PF",
        "offset 0",
        "magic 4d5a",
    ]);
    if enabled
        && matches
        && matches!(lines.next(), None | Some("mask ffff"))
        && lines.next().is_none()
    {
        Status::Good
    } else {
        Status::Wrong
    }
}

/// Read the global binfmt switch when the kernel exposes it alongside the handlers.
fn enabled(binfmt: &Path) -> io::Result<bool> {
    match fs::read_to_string(binfmt.join("status")) {
        Ok(state) => Ok(state.trim() == "enabled"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Use only fixed system paths for root setup. Explicit setup needs no user registry.
pub(super) fn run(mode: Mode, selected: bool) -> (i32, Vec<String>) {
    let wsl = match applicable() {
        Ok(wsl) => wsl,
        Err(error) => {
            return (
                2,
                vec![format!("{COMPONENT} unreadable /proc/version: {error}")],
            );
        }
    };
    #[cfg(target_os = "linux")]
    // SAFETY: geteuid is a read-only identity query.
    let root = unsafe { libc::geteuid() == 0 };
    #[cfg(not(target_os = "linux"))]
    let root = false;
    report(
        wsl,
        root,
        Path::new(BINFMT),
        Path::new("/etc/binfmt.d"),
        mode,
        selected,
    )
}

/// Include the WSL status in the full setup report.
pub(super) fn append(mode: Mode, report: &mut (i32, Vec<String>)) {
    let (code, rows) = run(mode, false);
    report.0 = report.0.max(code);
    report.1.extend(rows);
}

/// Apply persistently only with effective root. Check and preview perform only reads.
fn report(
    wsl: bool,
    root: bool,
    binfmt: &Path,
    config: &Path,
    mode: Mode,
    selected: bool,
) -> (i32, Vec<String>) {
    let row = |code, message: &str| (code, vec![format!("{COMPONENT} {message}")]);
    if !wsl {
        return row(0, Status::NotNeeded.label());
    }
    let live = inspect(binfmt);
    if live == Status::Unreadable {
        return row(2, live.label());
    }
    let rule = config.join(RULE_FILE);
    let persistent = match read_rule(&rule) {
        Ok(Some(bytes)) if bytes == RULE.as_bytes() => Status::Good,
        Ok(Some(_)) => Status::Wrong,
        Ok(None) => Status::Missing,
        Err(_) => return row(2, "persistent rule unreadable"),
    };
    if live == Status::Good && persistent == Status::Good {
        return row(0, live.label());
    }
    if mode == Mode::Check {
        return if live == Status::Good {
            row(1, &format!("persistent rule {}", persistent.label()))
        } else {
            row(1, live.label())
        };
    }
    if mode == Mode::DryRun {
        return row(
            0,
            "would install the binfmt.d rule and repair WSLInterop if needed",
        );
    }
    if !selected {
        return row(1, &format!("operator step. Run {REPAIR}"));
    }
    if !root {
        return row(1, &format!("requires root. Run {REPAIR}"));
    }
    match install(binfmt, &rule) {
        Ok(()) => row(0, Status::Good.label()),
        Err(error) => row(2, &format!("apply failed: {error}")),
    }
}

/// Read only regular rule files and distinguish absence from an unreadable rule.
fn read_rule(path: &Path) -> io::Result<Option<Vec<u8>>> {
    crate::atomic::regular(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Save a rule for systemd-binfmt and update only the named live kernel handler.
#[cfg(target_os = "linux")]
fn install(binfmt: &Path, rule: &Path) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let config = rule.parent().expect("binfmt.d directory");
    fs::create_dir_all(config)?;
    if !fs::symlink_metadata(config)?.is_dir() {
        return Err(io::Error::other("binfmt.d must be a directory"));
    }
    let _lock = crate::atomic::lock(rule)?;
    let live = inspect(binfmt);
    if live == Status::Unreadable {
        return Err(io::Error::other("WSLInterop state is unreadable"));
    }
    match read_rule(rule)? {
        Some(bytes) if bytes == RULE.as_bytes() => {}
        previous => {
            if let Some(bytes) = previous {
                crate::atomic::backup(rule, &bytes)?;
            }
            crate::atomic::stage_replacement(rule, |file| {
                file.write_all(RULE.as_bytes())?;
                file.set_permissions(fs::Permissions::from_mode(0o644))
            })?;
        }
    }
    if live != Status::Good {
        if !enabled(binfmt)? {
            return Err(io::Error::other("binfmt_misc is disabled"));
        }
        // Open register first, so an unavailable mount cannot remove an existing handler.
        let mut register = fs::OpenOptions::new()
            .write(true)
            .open(binfmt.join("register"))?;
        if live == Status::Wrong {
            fs::OpenOptions::new()
                .write(true)
                .open(binfmt.join(ENTRY))?
                .write_all(b"-1")?;
        }
        register.write_all(RULE.as_bytes())?;
    }
    let result = inspect(binfmt);
    if result == Status::Good {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "WSLInterop readback {}",
            result.label()
        )))
    }
}

/// System registration is Linux-only.
#[cfg(not(target_os = "linux"))]
fn install(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "Linux required"))
}

#[cfg(all(test, target_os = "linux"))]
#[path = "wsl_interop_tests.rs"]
mod tests;
