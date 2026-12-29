//! Model-free checks for the resolved native Codex turn.
use pg_worker_core::{
    codex_start_window::reserve,
    host_command::capture_with_environment_until as capture,
    host_readiness::{
        bwrap_start_failure, codex_sandbox::ReadBans, probe_read_ban, sandbox_unavailable,
        ReadBanProbe,
    },
    run::finalize::now,
};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(30);
const INVALID_LAB: &str = "sandbox_unavailable: cannot resolve the lab Codex launch";

pub(super) struct Launch<'a> {
    writer: &'a Command,
    prefix: Vec<&'a OsStr>,
    rules: Vec<String>,
}

impl<'a> Launch<'a> {
    pub(super) fn resolve(writer: &'a Command, codex: &Path) -> Result<Self, String> {
        let mut prefix: Vec<_> = writer.get_args().collect();
        let start = if writer.get_program() == codex.as_os_str() {
            0
        } else {
            prefix
                .windows(2)
                .rposition(|p| p == [codex.as_os_str(), OsStr::new("exec")])
                .ok_or(INVALID_LAB)?
                + 1
        };
        let exec = prefix.split_off(start);
        if exec.iter().any(|arg| {
            let arg = arg.to_string_lossy();
            arg.starts_with("sandbox_mode=") || arg == "--sandbox" || arg.starts_with("--sandbox=")
        }) {
            return Err("sandbox_unavailable: native launch has a legacy sandbox override".into());
        }
        let rules = exec
            .windows(2)
            .filter(|pair| pair[0] == "-c")
            .map(|pair| pair[1].to_string_lossy())
            .filter(|flag| {
                flag.starts_with("default_permissions=") || flag.starts_with("permissions.writer.")
            })
            .flat_map(|flag| ["-c".into(), flag.into_owned()])
            .collect();
        #[cfg(test)]
        let rules = super::super::test_seam::fixture_rules(rules);
        Ok(Self {
            writer,
            prefix,
            rules,
        })
    }

    pub(super) fn setting(&self, key: &str) -> Option<OsString> {
        if self.prefix.is_empty() {
            if cfg!(windows) && key == "USERPROFILE" {
                return std::env::var_os(key).filter(|v| !v.is_empty());
            }
            let (_, value) = self.writer.get_envs().find(|(name, _)| *name == key)?;
            return value.filter(|v| !v.is_empty()).map(OsStr::to_owned);
        }
        let env = self
            .prefix
            .windows(3)
            .position(|p| p == ["--", "/usr/bin/env", "-i"])?;
        self.prefix
            .get(env + 3..self.prefix.len() - 1)?
            .iter()
            .find_map(|arg| {
                let (name, value) = arg.to_str()?.split_once('=')?;
                (name == key && !value.is_empty()).then(|| value.into())
            })
    }

    /// Keep the admitted environment and grant only the helper file to the lab read probe.
    fn command(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        helper: Option<&Path>,
    ) -> Result<Command, String> {
        let mut cmd = Command::new(self.writer.get_program());
        let mut prefix = self.prefix.clone();
        if prefix.is_empty() {
            cmd.env_clear().envs(
                self.writer
                    .get_envs()
                    .filter_map(|(key, value)| Some((key, value?))),
            );
        } else if let Some(helper) = helper {
            let at = prefix
                .iter()
                .position(|arg| *arg == "--proc-self")
                .ok_or(INVALID_LAB)?;
            prefix.splice(at..at, [OsStr::new("--ro"), helper.as_os_str()]);
        }
        cmd.current_dir(self.writer.get_current_dir().unwrap_or(Path::new(".")));
        cmd.args(prefix).args(args).stdin(Stdio::null());
        Ok(cmd)
    }

    fn sandbox(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> Result<Command, String> {
        let mut cmd = self.command(["sandbox"], None)?;
        cmd.args(&self.rules)
            .args(["-c", "approval_policy=never", "--"])
            .args(args);
        Ok(cmd)
    }
}

fn retry(
    mut check: impl FnMut() -> Result<(), String>,
    mut wait: impl FnMut(Duration),
) -> Result<(), String> {
    for seconds in [60, 180, 600] {
        if check().is_ok() {
            return Ok(());
        }
        wait(Duration::from_secs(seconds));
    }
    check()
}

fn shell_probe(windows: bool, comspec: Option<OsString>) -> Vec<OsString> {
    if !windows {
        return ["/bin/sh", "-c", "test -r . && printf 'plangraph-ready\\n'"]
            .map(OsString::from)
            .into();
    }
    let mut args = vec![comspec.unwrap_or_else(|| "cmd.exe".into())];
    args.extend(["/d", "/c", "echo plangraph-ready"].map(OsString::from));
    args
}

/// Keep the first-line, length, and word boundaries of the original version check.
fn version_at_least_minimum(text: &str) -> bool {
    static VERSION: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\b(\d+)\.(\d+)\.(\d+)\b").unwrap());
    let separators = [
        '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ];
    let first = text.trim().split(separators).next().unwrap_or_default();
    let line: String = first.trim().chars().take(200).collect();
    VERSION.captures(&line).is_some_and(|parts| {
        matches!([1, 2, 3].map(|part| parts[part].parse::<u64>()),
            [Ok(major), Ok(minor), Ok(patch)] if [major, minor, patch] >= [0, 169, 0])
    })
}

fn stagger(state: &Path) -> Result<(), String> {
    #[cfg(unix)]
    let loaded = {
        let mut load = 0.0;
        // SAFETY: getloadavg writes at most one double to this stack slot.
        (unsafe { libc::getloadavg(&mut load, 1) == 1 })
            && load > std::thread::available_parallelism().map_or(1, |cores| cores.get()) as f64
    };
    #[cfg(not(unix))]
    let loaded = false;
    let delay = reserve(state, now(), loaded).map_err(|e| format!("preflight_start: {e}"))?;
    std::thread::sleep(Duration::from_secs_f64(delay));
    Ok(())
}

pub(super) fn run(state: &Path, codex_home: &Path, launch: Launch<'_>) -> Result<(), String> {
    let lab = !launch.prefix.is_empty();
    let scratch = match lab {
        true => PathBuf::from(launch.setting("TMPDIR").ok_or(INVALID_LAB)?),
        false => std::env::temp_dir(),
    };
    let unavailable =
        |e| sandbox_unavailable(&format!("{}: {e}", pg_spawnd::session::local_hostname()));
    let executable = std::env::current_exe().map_err(unavailable)?;
    let probe = ReadBanProbe::new(&scratch).map_err(unavailable)?;
    let bans = ReadBans::current(lab.then_some(codex_home)).map_err(unavailable)?;
    let args = probe
        .args(&bans, &launch.rules, &executable)
        .map_err(unavailable)?;
    let comspec = launch
        .setting("COMSPEC")
        .or_else(|| std::env::var_os("COMSPEC"));
    let shell = launch.sandbox(shell_probe(cfg!(windows), comspec))?;
    let head = launch.sandbox(["git", "cat-file", "-t", "HEAD"])?;
    let version = launch.command(["--version"], None)?;
    let mut controls = [
        ("version", "", version),
        ("shell", "plangraph-ready", shell),
        ("head", "commit", head),
    ];
    let mut read = launch.command(&args, Some(&executable))?;
    retry(
        || {
            for (label, expected, cmd) in &mut controls {
                let output = capture(cmd, Instant::now() + DEADLINE)
                    .map_err(|error| format!("preflight_{label}: {error}"))?;
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                let success = output.status.success();
                if *label == "version" {
                    let report = if stdout.is_empty() { stderr } else { stdout };
                    if !success || !version_at_least_minimum(&report) {
                        return Err("preflight_version: Codex CLI 0.169.0 or newer required".into());
                    }
                } else if !success || stdout.trim() != *expected {
                    return Err(match bwrap_start_failure(&stderr) {
                        Some(error) => unavailable(std::io::Error::other(error)),
                        None => format!("preflight_{label}: {label} probe failed"),
                    });
                }
            }
            probe_read_ban(&mut read).map_err(unavailable)
        },
        std::thread::sleep,
    )?;
    stagger(state)
}

#[cfg(test)]
#[path = "native_writer_preflight_tests.rs"]
mod tests;
