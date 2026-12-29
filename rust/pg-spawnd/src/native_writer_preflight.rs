//! Model-free checks for the resolved native Codex turn.
use super::Host;
use pg_worker_core::host_readiness::{
    probe_read_ban, sandbox_unavailable, unattended_codex_approval, ReadBanProbe,
};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const BACKOFF: [u64; 3] = [60, 180, 600];
const MIN_VERSION: [u64; 3] = [0, 169, 0];

/// The Codex invocation inside the resolved writer command and any outer lab wrapper.
struct Launch<'a> {
    writer: &'a Command,
    prefix: Vec<&'a OsStr>,
    lab_environment: Vec<&'a OsStr>,
    rules: Vec<String>,
}

impl<'a> Launch<'a> {
    /// Locate the Codex argument boundary and the environment carried by scope::wrap.
    fn resolve(writer: &'a Command, codex: &'a Path) -> Result<Self, String> {
        let args: Vec<_> = writer.get_args().collect();
        let (prefix, lab_environment, exec) = if writer.get_program() == codex.as_os_str() {
            (&args[..0], &args[..0], args.as_slice())
        } else {
            let invalid = "sandbox_unavailable: cannot resolve the lab Codex launch";
            let binary = args
                .windows(2)
                .rposition(|pair| pair == [codex.as_os_str(), OsStr::new("exec")])
                .ok_or(invalid)?;
            let prefix = &args[..=binary];
            let env = prefix
                .windows(3)
                .position(|part| part == ["--", "/usr/bin/env", "-i"])
                .ok_or(invalid)?
                + 3;
            (prefix, &args[env..binary], &args[binary + 1..])
        };
        let rules = exec
            .windows(2)
            .filter(|pair| pair[0] == "-c")
            .map(|pair| pair[1].to_string_lossy())
            .filter(|arg| {
                arg.starts_with("default_permissions=") || arg.starts_with("permissions.writer.")
            })
            .flat_map(|arg| ["-c".into(), arg.into_owned()])
            .collect();
        Ok(Self {
            writer,
            prefix: prefix.to_vec(),
            lab_environment: lab_environment.to_vec(),
            rules,
        })
    }

    /// Read an effective setting from the confined child environment.
    fn setting(&self, key: &str) -> Option<OsString> {
        if self.prefix.is_empty() {
            return self
                .writer
                .get_envs()
                .find(|(name, _)| *name == key)
                .and_then(|(_, value)| value)
                .filter(|value| !value.is_empty())
                .map(OsStr::to_owned);
        }
        self.lab_environment.iter().find_map(|entry| {
            let (name, value) = entry.to_str()?.split_once('=')?;
            (name == key && !value.is_empty()).then(|| OsString::from(value))
        })
    }

    /// Retarget the resolved launch. A lab read probe can execute the specific readiness binary.
    fn command(&self, args: &[OsString], helper: Option<&Path>) -> Result<Command, String> {
        let mut command = Command::new(self.writer.get_program());
        if self.prefix.is_empty() {
            command.env_clear().envs(
                self.writer
                    .get_envs()
                    .filter_map(|(key, value)| value.map(|v| (key, v))),
            );
        } else if let Some(helper) = helper {
            let at = self
                .prefix
                .iter()
                .position(|arg| *arg == "--proc-self")
                .ok_or("sandbox_unavailable: lab wrapper lacks its jail boundary")?;
            command
                .args(&self.prefix[..at])
                .arg("--ro")
                .arg(helper)
                .args(&self.prefix[at..]);
        } else {
            command.args(&self.prefix);
        }
        if let Some(cwd) = self.writer.get_current_dir() {
            command.current_dir(cwd);
        }
        command.args(args).stdin(Stdio::null());
        Ok(command)
    }

    /// Build the same Codex sandbox prefix for the shell and Git controls.
    fn sandbox(&self, child: &[OsString]) -> Vec<OsString> {
        ["sandbox".into()]
            .into_iter()
            .chain(self.rules.iter().map(OsString::from))
            .chain(["-c".into(), "approval_policy=never".into(), "--".into()])
            .chain(child.iter().cloned())
            .collect()
    }
}

/// Preserve the native startup budget for the version, shell, Git and read probes together.
fn retry(
    mut check: impl FnMut() -> Result<(), String>,
    mut wait: impl FnMut(Duration),
) -> Result<(), String> {
    for seconds in BACKOFF {
        if check().is_ok() {
            return Ok(());
        }
        wait(Duration::from_secs(seconds));
    }
    check()
}

/// Keep the existing command interpreter probe on each supported host platform.
fn shell_probe(windows: bool, comspec: Option<OsString>) -> Vec<OsString> {
    if windows {
        vec![
            comspec.unwrap_or_else(|| "cmd.exe".into()),
            "/d".into(),
            "/c".into(),
            "echo plangraph-ready".into(),
        ]
    } else {
        ["/bin/sh", "-c", "test -r . && printf 'plangraph-ready\\n'"]
            .into_iter()
            .map(Into::into)
            .collect()
    }
}

/// Bound each child operation without dropping the resolved environment.
fn run(launch: &Launch<'_>, args: &[OsString], label: &str) -> Result<Output, String> {
    pg_worker_core::host_command::capture_with_environment_until(
        &mut launch.command(args, None)?,
        Instant::now() + PROBE_TIMEOUT,
    )
    .map_err(|error| format!("preflight_{label}: {error}"))
}

/// Compare the selected executable's version with the unattended minimum.
fn recent_version(output: &Output) -> bool {
    static VERSION: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(\d+)\.(\d+)\.(\d+)").unwrap());
    let bytes = if output.stdout.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    };
    let text = String::from_utf8_lossy(bytes);
    output.status.success()
        && text
            .trim()
            .lines()
            .next()
            .and_then(|line| VERSION.captures(line.get(..line.len().min(200)).unwrap_or(line)))
            .and_then(|parts| {
                Some([
                    parts[1].parse().ok()?,
                    parts[2].parse().ok()?,
                    parts[3].parse().ok()?,
                ])
            })
            .is_some_and(|version| version >= MIN_VERSION)
}

/// Reserve the existing host start slot after successful preflight.
fn stagger(state: &Path) -> Result<(), String> {
    #[cfg(unix)]
    let loaded = {
        let mut load = 0.0;
        // SAFETY: getloadavg writes at most one double into this live stack slot.
        let measured = unsafe { libc::getloadavg(&mut load, 1) } == 1;
        measured
            && load > std::thread::available_parallelism().map_or(1, |cores| cores.get()) as f64
    };
    #[cfg(not(unix))]
    let loaded = false;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs_f64();
    let delay = pg_worker_core::codex_start_window::reserve(state, now, loaded)
        .map_err(|e| format!("preflight_start: {e}"))?;
    std::thread::sleep(Duration::from_secs_f64(delay));
    Ok(())
}

/// Run the probes through the actual Codex wrapper before any model turn.
pub(super) fn preflight(host: &Host, codex: &Path, writer: &Command) -> Result<(), String> {
    let launch = Launch::resolve(writer, codex)?;
    let codex_home = launch
        .setting("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            launch
                .setting("HOME")
                .or_else(|| launch.setting("USERPROFILE"))
                .or_else(|| {
                    if cfg!(windows) {
                        std::env::var_os("USERPROFILE")
                    } else {
                        None
                    }
                })
                .map(|home| PathBuf::from(home).join(".codex"))
        })
        .ok_or("preflight_approval: Codex settings home is unavailable")?;
    if !unattended_codex_approval(&codex_home) {
        return Err(
            "preflight_approval: the unattended writer requires approval_policy=never".into(),
        );
    }
    let unavailable = |error: std::io::Error| {
        sandbox_unavailable(&format!(
            "{}: {error}",
            pg_spawnd::session::local_hostname()
        ))
    };
    let scratch = if launch.prefix.is_empty() {
        std::env::temp_dir()
    } else {
        PathBuf::from(
            launch
                .setting("TMPDIR")
                .ok_or("sandbox_unavailable: lab scratch is missing")?,
        )
    };
    let executable = std::env::current_exe().map_err(unavailable)?;
    let probe = ReadBanProbe::new(&scratch).map_err(unavailable)?;
    let read = probe
        .args(&launch.rules, &executable)
        .map_err(unavailable)?;
    let comspec = launch
        .setting("COMSPEC")
        .or_else(|| std::env::var_os("COMSPEC"));
    let shell = launch.sandbox(&shell_probe(cfg!(windows), comspec));
    let head = launch.sandbox(&["git".into(), "cat-file".into(), "-t".into(), "HEAD".into()]);
    retry(
        || {
            if !recent_version(&run(&launch, &["--version".into()], "version")?) {
                return Err("preflight_version: Codex CLI 0.169.0 or newer required".into());
            }
            for (label, args, expected) in [
                ("shell", &shell, "plangraph-ready"),
                ("head", &head, "commit"),
            ] {
                let output = run(&launch, args, label)?;
                if !output.status.success()
                    || String::from_utf8_lossy(&output.stdout).trim() != expected
                {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    if let Some(error) =
                        pg_worker_core::host_readiness::bwrap_start_failure(&stderr)
                    {
                        return Err(unavailable(std::io::Error::other(error)));
                    }
                    return Err(format!("preflight_{label}: {label} probe failed"));
                }
            }
            probe_read_ban(&mut launch.command(&read, Some(&executable))?).map_err(unavailable)
        },
        std::thread::sleep,
    )?;
    stagger(&host.state)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An early read-probe timeout gets the same retry budget as the other operations.
    #[test]
    fn bounded_retry_covers_read_probe_timeouts() {
        let mut delays = Vec::new();
        let mut attempts = 0;
        retry(
            || {
                attempts += 1;
                if attempts < 3 {
                    Err("read probe timed out".into())
                } else {
                    Ok(())
                }
            },
            |delay| delays.push(delay.as_secs()),
        )
        .unwrap();
        assert_eq!(attempts, 3);
        assert_eq!(delays, [60, 180]);
        let mut attempts = 0;
        let mut delays = Vec::new();
        assert_eq!(
            retry(
                || {
                    attempts += 1;
                    Err("denial unproven".into())
                },
                |delay| delays.push(delay.as_secs())
            ),
            Err("denial unproven".into())
        );
        assert_eq!(attempts, 4);
        assert_eq!(delays, [60, 180, 600]);
    }

    /// Keep Windows on its installed shell, independent of Unix tools.
    #[test]
    fn windows_shell_plan_keeps_comspec() {
        assert_eq!(
            shell_probe(true, Some("fixture-cmd.exe".into())),
            ["fixture-cmd.exe", "/d", "/c", "echo plangraph-ready"]
        );
    }

    /// The probe retains the actual shell wrapper, isolated home and additive lab rules.
    #[cfg(target_os = "linux")]
    #[test]
    fn resolved_lab_preflight_reuses_wrapper_and_rules() {
        use pg_worker_core::{cargo_build_target::Placement, lab_profile::Lab};
        let fixture = tempfile::tempdir().unwrap();
        let (mut host, _, _) = super::super::super::sandbox_tests::fixture_host(&fixture);
        let run = host.record_path.parent().unwrap();
        let target = fixture.path().join("build");
        let auth_home = fixture.path().join("dedicated");
        for dir in [run, &host.reviews, &target, &auth_home] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(
            &host.record_path,
            serde_json::json!({"cargo_build": Placement::legacy(target)}).to_string(),
        )
        .unwrap();
        let executable = std::env::current_exe().unwrap();
        host.lab = Lab {
            enabled: true,
            jail_bin: Some(executable.clone()),
            writer_home: Some(auth_home.clone()),
            ..Default::default()
        };
        let writer = host
            .writer_command(&executable, Some("fixture"), run)
            .unwrap();
        let launch = Launch::resolve(&writer, &executable).unwrap();
        assert_eq!(
            launch.setting("CODEX_HOME"),
            Some(auth_home.canonicalize().unwrap().into())
        );
        let original = launch
            .rules
            .iter()
            .find(|flag| flag.starts_with("permissions.writer.filesystem="))
            .unwrap();
        assert!(original.contains(&format!("{:?}=\"none\"", auth_home.join("auth.json"))));
        let probe = ReadBanProbe::new(&run.join("lab-tmp")).unwrap();
        let read = probe.args(&launch.rules, &executable).unwrap();
        let command = launch.command(&read, Some(&executable)).unwrap();
        assert_eq!(command.get_program(), writer.get_program());
        assert_eq!(command.get_current_dir(), writer.get_current_dir());
        let args: Vec<_> = command.get_args().collect();
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--ro".as_ref(), executable.as_os_str()]));
        assert!(args.iter().any(|arg| arg
            .to_string_lossy()
            .starts_with(original.trim_end_matches('}'))));
        assert!(args.contains(&OsStr::new("--child-start")));
        assert!(!args.contains(&OsStr::new("exec")));
    }
}
