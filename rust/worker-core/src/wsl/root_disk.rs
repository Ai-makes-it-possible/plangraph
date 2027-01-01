//! Identify the Windows volume containing the root disk of this WSL distribution.

use crate::{host_command, lockfile::lock_private, run::record_io};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
const REG: &str = "/mnt/c/Windows/System32/reg.exe";
const MAX_WAIT: Duration = Duration::from_secs(2);

/// Read the distribution's backing letter once per boot, within the collector's deadline.
pub fn root_drive(state: &Path, until: Instant) -> Option<char> {
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    cached_drive(state, boot.trim(), || {
        let distro = env::var("WSL_DISTRO_NAME").ok();
        let sockets = fs::read_to_string("/proc/net/unix").ok()?;
        let sockets = super::interop_sockets(Path::new("/run/WSL"), &sockets);
        let key = format!(r"HKCU\{LXSS}");
        try_sockets(sockets, until, |socket, end| {
            let output = host_command::output_before(
                Command::new("/init")
                    .current_dir("/mnt/c")
                    .env("WSL_INTEROP", socket)
                    .args([REG, REG, "query", &key, "/s"]),
                MAX_WAIT,
                Some(end),
            )
            .ok()?;
            registry_drive(std::str::from_utf8(&output).ok()?, distro.as_deref())
        })
    })
}

/// Keep successful letters only and let one collector query an empty cache at a time.
fn cached_drive(state: &Path, boot: &str, read: impl FnOnce() -> Option<char>) -> Option<char> {
    if boot.is_empty() {
        return None;
    }
    let cache = state.join("wsl-root-drive");
    let kept = || {
        let text = record_io::read_bounded_regular(&cache, 128).ok()?;
        let (saved_boot, letter) = text.split_once('\n')?;
        match letter.as_bytes() {
            [letter] if saved_boot == boot && letter.is_ascii_uppercase() => {
                Some(char::from(*letter))
            }
            _ => None,
        }
    };
    if let Some(letter) = kept() {
        return Some(letter);
    }
    record_io::ensure_private_dir(state).ok()?;
    let _guard = lock_private(&state.join("wsl-root-drive.lock"), Duration::ZERO).ok()?;
    kept().or_else(|| {
        let letter = read()?;
        let _ = record_io::atomic_write_private(&cache, format!("{boot}\n{letter}").as_bytes());
        Some(letter)
    })
}

/// Reserve time for older listeners in case a newer one hangs.
fn try_sockets(
    sockets: Vec<PathBuf>,
    until: Instant,
    mut read: impl FnMut(&Path, Instant) -> Option<char>,
) -> Option<char> {
    let attempts = sockets.len().min(3);
    for (index, socket) in sockets.iter().take(attempts).enumerate() {
        let now = Instant::now();
        if now >= until {
            break;
        }
        let share = (until - now) / (attempts - index) as u32;
        if let Some(letter) = read(socket, now + share.min(MAX_WAIT)) {
            return Some(letter);
        }
    }
    None
}

/// Require one matching distribution, including when the process has no distribution name.
fn registry_drive(text: &str, distro: Option<&str>) -> Option<char> {
    let distro = distro.filter(|name| !name.is_empty());
    let prefix = format!(r"HKEY_CURRENT_USER\{LXSS}\");
    let mut records = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .peekable();
    let mut matches = Vec::new();
    while let Some(header) = records.next() {
        let Some(key) = header.strip_prefix(&prefix) else {
            continue;
        };
        if key.is_empty() || key.contains('\\') {
            continue;
        }
        let mut name = None;
        let mut base = None;
        let mut file = None;
        while records
            .peek()
            .is_some_and(|line| line.starts_with(char::is_whitespace))
        {
            let line = records.next()?.trim();
            let Some((field, value)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let Some(value) = value
                .trim_start()
                .strip_prefix("REG_SZ")
                .filter(|v| v.starts_with(char::is_whitespace))
            else {
                continue;
            };
            match field {
                "DistributionName" => name = Some(value.trim()),
                "BasePath" => base = Some(value.trim()),
                "VhdFileName" => file = Some(value.trim()),
                _ => {}
            }
        }
        if distro.is_none_or(|wanted| name.is_some_and(|name| name.eq_ignore_ascii_case(wanted))) {
            matches.push((name, base, file));
        }
    }
    let [(Some(_), base, file)] = matches.as_slice() else {
        return None;
    };
    if let Some(file) = file.filter(|file| file.starts_with(['\\', '/']) || file.contains(':')) {
        return drive_letter(file);
    }
    drive_letter((*base)?)
}

/// Extract a drive letter from a DOS path, including the extended-length form.
fn drive_letter(path: &str) -> Option<char> {
    match path.strip_prefix(r"\\?\").unwrap_or(path).as_bytes() {
        [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic() => {
            Some(char::from(letter.to_ascii_uppercase()))
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "root_disk_tests.rs"]
mod tests;
