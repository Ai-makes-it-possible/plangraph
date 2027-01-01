//! WSL defaults that affect attempt confinement.

use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
mod root_disk;
#[cfg(target_os = "linux")]
pub use root_disk::root_drive;
#[cfg(not(target_os = "linux"))]
pub fn root_drive(_: &Path, _: std::time::Instant) -> Option<char> {
    None
}

/// Order listening WSL stream sockets from newest to oldest, ignoring abandoned files.
pub fn interop_sockets(dir: &Path, sockets: &str) -> Vec<PathBuf> {
    let mut listeners: Vec<_> = sockets
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            if fields.nth(3)? != "00010000" || fields.next()? != "0001" {
                return None;
            }
            let path = Path::new(fields.nth(2)?);
            if path.parent() != Some(dir) || !path.file_name()?.to_str()?.ends_with("_interop") {
                return None;
            }
            Some((fs::metadata(path).ok()?.modified().ok()?, path))
        })
        .collect();
    listeners.sort_unstable_by(|a, b| b.cmp(a));
    listeners
        .into_iter()
        .map(|(_, path)| path.to_owned())
        .collect()
}
pub const CACHE_GUARD_FLOOR_MB: u64 = 20_480;

fn strip_comment(line: &str) -> &str {
    let end = line.find(['#', ';']).unwrap_or(line.len());
    &line[..end]
}

fn has_disabled(text: &str, wanted: &str) -> bool {
    let mut section = String::new();

    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }

        if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = inner.trim().to_ascii_lowercase();
            continue;
        }

        if section != wanted {
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            if key.trim().eq_ignore_ascii_case("enabled")
                && value.trim().eq_ignore_ascii_case("false")
            {
                return true;
            }
        }
    }

    false
}

/// Reports WSL defaults that can widen the worker's host exposure.
///
/// `None` means `/etc/wsl.conf` is absent, so both findings are reported
/// conservatively.
pub fn wsl_findings(wsl_conf: Option<&str>) -> Vec<String> {
    let text = wsl_conf.unwrap_or("");
    let mut findings = Vec::new();

    if !has_disabled(text, "automount") {
        findings.push("automount enabled".to_string());
    }
    if !has_disabled(text, "interop") {
        findings.push("interop enabled".to_string());
    }

    findings
}

/// Whether an `osrelease` string identifies a WSL kernel.
pub fn is_wsl(osrelease: &str) -> bool {
    osrelease.to_ascii_lowercase().contains("microsoft")
}

/// The warnings to print at worker startup: nothing on a non-WSL kernel, and
/// on WSL one entry per [`wsl_findings`] finding (empty when both defaults are
/// hardened). The caller owns the `warning: WSL ` prefix and the destination;
/// this is the whole rule, so a test can reach every branch without touching
/// `/proc` or `/etc`.
pub fn startup_warnings(osrelease: &str, wsl_conf: Option<&str>) -> Vec<String> {
    if !is_wsl(osrelease) {
        return Vec::new();
    }
    wsl_findings(wsl_conf)
}

/// Identify the most specific Windows filesystem for a WSL path.
pub fn windows_mount(path: &Path, is_wsl: bool, mountinfo: &str) -> bool {
    if !is_wsl {
        return false;
    }
    // mountinfo octal-escapes these four characters in mount point paths.
    let escaped = path
        .to_string_lossy()
        .replace('\\', "\\134")
        .replace(' ', "\\040")
        .replace('\t', "\\011")
        .replace('\n', "\\012");
    let mount = mountinfo
        .lines()
        .filter_map(|line| {
            let (fields, fs) = line.split_once(" - ")?;
            let point = Path::new(fields.split_whitespace().nth(4)?);
            (point != Path::new("/") && Path::new(&escaped).starts_with(point))
                .then_some((point.as_os_str().len(), fs.split_whitespace().next()?))
        })
        .max_by_key(|&(length, _)| length);
    match mount {
        Some((_, filesystem)) => matches!(filesystem, "drvfs" | "9p"),
        None => path.strip_prefix("/mnt").ok().and_then(|relative| relative.iter().next()).is_some_and(
            |drive| matches!(drive.as_encoded_bytes(), [letter] if letter.is_ascii_alphabetic()),
        ),
    }
}

/// Capture the kernel and mount information used to classify paths during admission.
pub fn mount_context() -> (bool, String) {
    let read = |path| std::fs::read_to_string(path).unwrap_or_default();
    let wsl = cfg!(target_os = "linux") && is_wsl(&read("/proc/sys/kernel/osrelease"));
    (
        wsl,
        if wsl {
            read("/proc/self/mountinfo")
        } else {
            String::new()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn absent_conf_reports_both() {
        assert_eq!(
            wsl_findings(None),
            expected(&["automount enabled", "interop enabled"])
        );
    }

    #[test]
    fn empty_conf_reports_both() {
        assert_eq!(
            wsl_findings(Some("")),
            expected(&["automount enabled", "interop enabled"])
        );
    }

    #[test]
    fn automount_disabled_only_reports_interop() {
        let conf = "[automount]\nenabled=false\n";
        assert_eq!(wsl_findings(Some(conf)), expected(&["interop enabled"]));
    }

    #[test]
    fn interop_disabled_only_reports_automount() {
        let conf = "[interop]\nenabled=false\n";
        assert_eq!(wsl_findings(Some(conf)), expected(&["automount enabled"]));
    }

    #[test]
    fn both_disabled_reports_nothing() {
        let conf = "[automount]\nenabled=false\n[interop]\nenabled=false\n";
        assert!(wsl_findings(Some(conf)).is_empty());
    }

    #[test]
    fn parse_ignores_case_space_and_comments() {
        let conf =
            "\n[ Automount ]\nEnabled = FALSE # no auto\n[interop]\n enabled=false ; no interop\n";
        assert!(wsl_findings(Some(conf)).is_empty());
    }

    #[test]
    fn commented_sections_do_not_count() {
        let conf = "# [automount]\n; enabled=false\n[interop]\n# enabled=false\n";
        assert_eq!(
            wsl_findings(Some(conf)),
            expected(&["automount enabled", "interop enabled"])
        );
    }

    #[test]
    fn startup_is_silent_off_wsl() {
        // Not WSL, whatever the conf says: the conf is not even read.
        assert!(startup_warnings("Linux 6.1.0-generic", None).is_empty());
        assert!(startup_warnings(
            "Linux 6.1.0-generic",
            Some("[automount]\nenabled=false\n[interop]\nenabled=false\n")
        )
        .is_empty());
    }

    #[test]
    fn startup_is_silent_on_wsl_with_both_disabled() {
        assert!(startup_warnings(
            "Linux 5.15.0-microsoft-standard-WSL2",
            Some("[automount]\nenabled=false\n[interop]\nenabled=false\n")
        )
        .is_empty());
    }

    #[test]
    fn startup_without_a_conf_reports_two_warnings() {
        let warnings = startup_warnings("Linux 5.15.0-microsoft-standard-WSL2", None);
        assert_eq!(
            warnings,
            expected(&["automount enabled", "interop enabled"])
        );
    }

    #[test]
    fn is_wsl_matches_case_insensitively() {
        assert!(is_wsl("Linux 5.15.0-microsoft-standard-WSL2"));
        assert!(is_wsl("Linux 5.15.0-MICROSOFT-standard-WSL2"));
        assert!(!is_wsl("Linux 6.1.0-generic"));
    }
}
