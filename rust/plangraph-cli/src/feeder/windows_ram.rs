//! Free RAM on a WSL host. WSL's `MemAvailable` counts memory the Windows side already uses,
//! so admission takes the lower of it and Windows' own free physical memory (read through WSL
//! interop), less a Windows floor. On failure the caller uses WSL memory alone and
//! can still report a fresh cached Windows reading alongside the failure notice.
use super::{deadline::source_deadline, Env};
use pg_worker_core::host_command;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Longest wait for the PowerShell read before the host falls back to the cached value.
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const CACHE_FILE: &str = "windows-free-ram.json";

/// Read an independently sampled Windows reading with the normal freshness bound.
pub(super) fn read_task_sample(path: &Path, now: i64, max_age: i64) -> Result<WindowsRam, String> {
    cached_sample(path, now, max_age, "windows_task")
        .ok_or_else(|| format!("windows_ram_unreadable: no Windows task sample within {max_age}s"))
}

/// Publish the Windows host probe for a scheduled task to share with WSL.
pub(super) fn publish_sample(path: &Path) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("run this command on Windows".into());
    }
    let memory = pg_worker_core::host_probe::probe("local").map_err(|error| error.to_string())?;
    let row = serde_json::json!({
        "free_bytes":memory.mem_available_mb.saturating_mul(1024 * 1024),
        "at":chrono::Utc::now().timestamp()
    });
    crate::atomic::write(path, row.to_string().as_bytes()).map_err(|error| error.to_string())
}

/// Decode a fresh sample and reject values from the future.
fn cached_sample(path: &Path, now: i64, max_age: i64, source: &'static str) -> Option<WindowsRam> {
    let value: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let at = value["at"].as_i64()?;
    (at <= now && now.saturating_sub(at) <= max_age).then_some(WindowsRam {
        free_bytes: value["free_bytes"].as_u64()?,
        source,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WindowsRam {
    pub free_bytes: u64,
    /// `live` for a fresh read, `cached` for the last value after a failed read.
    pub source: &'static str,
}

/// WSL shows in the kernel version string (`microsoft`) and sets `WSL_INTEROP` in sessions.
pub(super) fn is_wsl(proc_version: &str, interop: Option<&str>) -> bool {
    interop.is_some_and(|v| !v.is_empty())
        || proc_version.to_ascii_lowercase().contains("microsoft")
}

/// `FreePhysicalMemory` is reported in KiB.
fn parse_free_kb(out: &str) -> Result<u64, String> {
    out.trim()
        .parse::<u64>()
        .map(|kb| kb.saturating_mul(1024))
        .map_err(|_| {
            format!(
                "unexpected powershell output {:?}",
                out.trim().chars().take(40).collect::<String>()
            )
        })
}

/// Windows' free physical memory in bytes via `powershell.exe`, killed after `READ_TIMEOUT`.
pub(super) fn read_powershell(env: &Env) -> Result<u64, String> {
    let mut command = powershell_command(env).map_err(|e| format!("powershell.exe: {e}"))?;
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "(Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory",
    ]);
    let out = host_command::output_before(&mut command, READ_TIMEOUT, source_deadline())
        .map_err(|e| format!("powershell.exe: {e}"))?;
    parse_free_kb(&String::from_utf8_lossy(&out))
}

/// Reconstruct Windows interop for a user service without the interactive WSL environment.
fn powershell_command(env: &Env) -> Result<Command, String> {
    powershell_command_with(env, discover_interop)
}

fn powershell_command_with(
    env: &Env,
    discover: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<Command, String> {
    let supplied = env.get("WSL_INTEROP").filter(|path| !path.is_empty());
    let configured_exe = env.get("PATH").and_then(|path| {
        std::env::split_paths(path)
            .map(|path| path.join("powershell.exe"))
            .find(|path| path.is_file())
    });
    let exe = configured_exe.unwrap_or_else(|| {
        PathBuf::from("/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe")
    });
    let interop = supplied.map_or_else(discover, |path| Ok(path.into()))?;
    let mut command = Command::new(exe);
    command.env("WSL_INTEROP", interop);
    Ok(command)
}

fn discover_interop() -> Result<PathBuf, String> {
    let sockets = fs::read_to_string("/proc/net/unix")
        .map_err(|e| format!("cannot read WSL interop sockets: {e}"))?;
    newest_interop_socket(Path::new("/run/WSL"), &sockets)
        .ok_or_else(|| "no listening WSL interop socket in /run/WSL".into())
}

/// Pick the newest listening WSL stream socket. The kernel table excludes abandoned files
/// and lets the probe select a live socket without opening a second interop connection.
fn newest_interop_socket(dir: &Path, sockets: &str) -> Option<std::path::PathBuf> {
    sockets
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
        .max()
        .map(|(_, path)| path.to_path_buf())
}

/// The Windows free RAM from `read`; a failed read uses the cached last value while it is at
/// most `max_age` seconds old and otherwise refuses with `windows_ram_unreadable`. A live
/// value is cached unless `dry` (a dry run writes no state).
pub(super) fn read_with_cache(
    read: impl FnOnce() -> Result<u64, String>,
    cache_dir: &Path,
    now: i64,
    max_age: i64,
    dry: bool,
) -> Result<WindowsRam, String> {
    let cache = cache_dir.join(CACHE_FILE);
    match read() {
        Ok(free_bytes) => {
            if !dry {
                let row = serde_json::json!({"free_bytes":free_bytes,"at":now});
                let _ = crate::atomic::write(&cache, row.to_string().as_bytes());
            }
            Ok(WindowsRam {
                free_bytes,
                source: "live",
            })
        }
        Err(why) => cached_sample(&cache, now, max_age, "cached").ok_or_else(|| {
            format!("windows_ram_unreadable: {why}; no cached value within {max_age}s")
        }),
    }
}

/// Free RAM admission may use: WSL's view, capped by Windows free memory less its floor.
pub(super) fn effective_free(
    wsl_bytes: u64,
    windows: Option<WindowsRam>,
    windows_floor: u64,
) -> u64 {
    windows.map_or(wsl_bytes, |w| {
        wsl_bytes.min(w.free_bytes.saturating_sub(windows_floor))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const GB: u64 = 1_000_000_000;

    /// A configured executable wins even if the unit has no interactive interop variable.
    #[test]
    fn configured_powershell_precedes_the_stock_executable() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("powershell.exe");
        fs::write(&fake, "fixture").unwrap();
        let env = Env::from([("PATH".into(), dir.path().to_string_lossy().into_owned())]);
        let socket = dir.path().join("fixture_interop");
        let command = powershell_command_with(&env, || Ok(socket.clone())).unwrap();
        assert_eq!(command.get_program(), fake.as_os_str());
        assert_eq!(
            command
                .get_envs()
                .find(|(name, _)| *name == "WSL_INTEROP")
                .unwrap()
                .1,
            Some(socket.as_os_str())
        );
        let mut supplied = env;
        supplied.insert("WSL_INTEROP".into(), socket.to_string_lossy().into());
        let command =
            powershell_command_with(&supplied, || panic!("supplied socket wins")).unwrap();
        assert_eq!(command.get_program(), fake.as_os_str());
        assert_eq!(
            command
                .get_envs()
                .find(|(name, _)| *name == "WSL_INTEROP")
                .unwrap()
                .1,
            Some(socket.as_os_str())
        );
    }

    /// Services ignore dead files and connected clients when locating the interop listener.
    #[test]
    fn selects_the_newest_listening_interop_socket() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("1_interop");
        let newest = dir.path().join("2_interop");
        let dead = dir.path().join("3_interop");
        let client = dir.path().join("4_interop");
        let listed = |flags: &str, path: &Path| {
            format!(
                "0000: 00000002 00000000 {flags} 0001 01 123 {}\n",
                path.display()
            )
        };
        for path in [&old, &newest, &dead, &client] {
            fs::write(path, "fixture").unwrap();
        }
        let file = fs::File::options().write(true).open(&old).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let table =
            listed("00010000", &old) + &listed("00000000", &client) + &listed("00010000", &newest);
        assert_eq!(newest_interop_socket(dir.path(), &table), Some(newest));
        assert_eq!(
            newest_interop_socket(dir.path(), &listed("00000000", &client)),
            None
        );
    }

    #[test]
    fn wsl_is_told_from_the_kernel_string_or_the_interop_variable() {
        assert!(is_wsl("Linux version 6.18-microsoft-standard-WSL2", None));
        assert!(is_wsl(
            "Linux version 6.8 generic",
            Some("/run/WSL/1_interop")
        ));
        assert!(!is_wsl("Linux version 6.8.0-generic", None));
        assert!(!is_wsl("Linux version 6.8.0-generic", Some("")));
    }
    #[test]
    fn powershell_output_is_kib_and_anything_else_is_refused() {
        assert_eq!(parse_free_kb("18874368\r\n").unwrap(), 18_874_368 * 1024);
        assert!(parse_free_kb("").is_err());
        assert!(parse_free_kb("Get-CimInstance: error").is_err());
    }
    #[test]
    fn the_lower_of_wsl_and_windows_less_the_windows_floor_wins() {
        // WSL reports 85 GB while Windows has 19.2 GB free.
        let win = Some(WindowsRam {
            free_bytes: 19_200_000_000,
            source: "live",
        });
        assert_eq!(effective_free(85 * GB, win, 6 * GB), 13_200_000_000);
        // WSL lower than Windows: WSL wins. No Windows value (not WSL): WSL as is.
        assert_eq!(effective_free(5 * GB, win, 6 * GB), 5 * GB);
        assert_eq!(effective_free(85 * GB, None, 6 * GB), 85 * GB);
        // Windows below its floor admits nothing.
        let low = Some(WindowsRam {
            free_bytes: 4 * GB,
            source: "live",
        });
        assert_eq!(effective_free(85 * GB, low, 6 * GB), 0);
    }
    #[test]
    fn a_failed_read_uses_the_cache_for_one_window_then_refuses_with_the_reason() {
        let d = tempfile::tempdir().unwrap();
        let now = 1_800_000_000;
        let ok = read_with_cache(|| Ok(19 * GB), d.path(), now, 300, false).unwrap();
        assert_eq!(
            ok,
            WindowsRam {
                free_bytes: 19 * GB,
                source: "live"
            }
        );
        let calls = Cell::new(0);
        let fail = || {
            calls.set(calls.get() + 1);
            Err("powershell.exe timed out after 15s".to_string())
        };
        let cached = read_with_cache(fail, d.path(), now + 120, 300, false).unwrap();
        assert_eq!(
            cached,
            WindowsRam {
                free_bytes: 19 * GB,
                source: "cached"
            }
        );
        let err = read_with_cache(fail, d.path(), now + 301, 300, false).unwrap_err();
        assert!(
            err.starts_with("windows_ram_unreadable: powershell.exe timed out"),
            "{err}"
        );
        // No cache at all refuses too, and a dry run writes none.
        let empty = tempfile::tempdir().unwrap();
        assert!(read_with_cache(fail, empty.path(), now, 300, false).is_err());
        read_with_cache(|| Ok(GB), empty.path(), now, 300, true).unwrap();
        assert!(!empty.path().join(CACHE_FILE).exists());
    }
}
