//! Model-free checks for the resolved native Codex turn.
use super::Host;
use pg_worker_core::{
    codex_denial::{ReadBans, ReadDenialProbe},
    codex_start_window::reserve,
    host_command::capture_with_environment_until as capture,
    host_readiness::{bwrap_start_failure, sandbox_unavailable, unattended_codex_approval},
    run::{finalize::now, record_file, record_io::atomic_write_private},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(30);
const INVALID_LAB: &str = "sandbox_unavailable: cannot resolve the lab Codex launch";
const BINDING: &str = "native_read_denial";

fn binding_path(host: &Host) -> PathBuf {
    host.state.join(BINDING).join(&host.run_id)
}

/// Bind at the first production turn, before the normal turn record is published.
pub(in crate::native_writer_host) fn bind(host: &Host, record: &mut Value) -> Result<(), String> {
    let started = record["writer_turns"].get(0).is_some();
    if binding(host, record)?.is_some() || started || record["session_id"].is_string() {
        return Ok(());
    }
    let lab_home = host.record_path.with_file_name("lab-home");
    let lab = host.lab.writer_home.as_deref().unwrap_or(&lab_home);
    let lab = host.lab.enabled.then_some(lab);
    if let Some(bans) = ReadBans::current(&host.cwd, lab).map_err(unavailable)? {
        let bytes = serde_json::to_vec(&bans).map_err(|e| unavailable(e.into()))?;
        atomic_write_private(&binding_path(host), &bytes).map_err(unavailable)?;
        record[BINDING] = serde_json::json!(format!("{:x}", Sha256::digest(bytes)));
    }
    Ok(())
}

/// Reopen only a policy that agrees with the supervisor's saved binding.
pub(super) fn binding(host: &Host, record: &Value) -> Result<Option<ReadBans>, String> {
    match (
        record.get(BINDING),
        record_file::read_bytes(&binding_path(host)),
    ) {
        (None, Err(record_file::ReadError::Missing)) => Ok(None),
        (Some(digest), Ok(bytes)) if *digest == format!("{:x}", Sha256::digest(&bytes)) => {
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| unavailable(e.into()))
        }
        _ => Err(sandbox_unavailable(
            "native writer credential denial binding is missing or inconsistent",
        )),
    }
}

/// Report probe failures through the spawner's portable local-host resolver.
fn unavailable(error: std::io::Error) -> String {
    let host = crate::lane_admit::local_batch_host();
    sandbox_unavailable(&format!("{host}: {error}"))
}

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
    mut check: impl FnMut() -> io::Result<()>,
    mut wait: impl FnMut(Duration),
) -> io::Result<()> {
    for seconds in [60, 180, 600] {
        match check() {
            Err(error) if error.kind() != io::ErrorKind::InvalidData => {
                wait(Duration::from_secs(seconds))
            }
            result => return result,
        }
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
    // The original parser treats Unicode letters and numbers and '_' as word characters.
    static VERSION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?:^|[^\p{L}\p{N}_])(\d+)\.(\d+)\.(\d+)(?:$|[^\p{L}\p{N}_])").unwrap()
    });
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
        #[cfg(target_os = "linux")]
        let cores = crate::agent_view_resources::affinity().map(|count| count as f64);
        #[cfg(not(target_os = "linux"))]
        // SAFETY: sysconf reads a system property without using a pointer.
        let cores =
            Some(unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) } as f64).filter(|n| *n > 0.0);
        // SAFETY: getloadavg writes at most one double to this stack slot.
        (unsafe { libc::getloadavg(&mut load, 1) == 1 }) && cores.is_some_and(|cores| load > cores)
    };
    #[cfg(not(unix))]
    let loaded = false;
    let delay = reserve(state, now(), loaded).map_err(|e| format!("preflight_start: {e}"))?;
    std::thread::sleep(Duration::from_secs_f64(delay));
    Ok(())
}

/// Run enabled writer preflight through the real direct or lab-wrapped launch.
pub(super) fn run(
    state: &Path,
    codex: &Path,
    writer: &Command,
    bans: &ReadBans,
) -> Result<(), String> {
    let launch = Launch::resolve(writer, codex)?;
    let home = launch
        .setting("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            launch
                .setting("HOME")
                .or_else(|| launch.setting("USERPROFILE"))
                .map(|home| PathBuf::from(home).join(".codex"))
        })
        .ok_or("preflight_approval: Codex settings home is unavailable")?;
    let home = writer
        .get_current_dir()
        .unwrap_or(Path::new("."))
        .join(home);
    bans.check_codex_home(&home).map_err(unavailable)?;
    if !unattended_codex_approval(&home) {
        return Err(
            "preflight_approval: the unattended writer requires approval_policy=never".into(),
        );
    }
    let scratch = if launch.prefix.is_empty() {
        std::env::temp_dir()
    } else {
        PathBuf::from(launch.setting("TMPDIR").ok_or(INVALID_LAB)?)
    };
    let executable = std::env::current_exe().map_err(unavailable)?;
    let probe = ReadDenialProbe::new(&scratch, None).map_err(unavailable)?;
    let args = probe
        .args(bans, &launch.rules, &executable)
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
                    .map_err(|error| io::Error::other(format!("preflight_{label}: {error}")))?;
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                let version = *label == "version";
                let valid = if version {
                    version_at_least_minimum(if stdout.is_empty() { &stderr } else { &stdout })
                } else {
                    stdout.trim() == *expected
                };
                if output.status.success() && valid {
                    continue;
                }
                let reason = match bwrap_start_failure(&stderr) {
                    _ if version => "preflight_version: Codex CLI 0.169.0 or newer required".into(),
                    Some(error) => unavailable(io::Error::other(error)),
                    None => format!("preflight_{label}: {label} probe failed"),
                };
                return Err(io::Error::other(reason));
            }
            probe
                .check(&mut read)
                .map_err(|error| io::Error::new(error.kind(), unavailable(error)))
        },
        std::thread::sleep,
    )
    .map_err(|error| error.to_string())?;
    stagger(state)
}

#[cfg(test)]
#[path = "native_writer_read_preflight_tests.rs"]
mod tests;
