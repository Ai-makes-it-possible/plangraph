//! Token-free validation of the admitted native Codex sandbox.
use super::{Host, Path};
use crate::native_writer_sandbox::{sandbox_options, write_probe_targets};
use std::{process::Command, time::Duration};

/// Test the resolved Codex executable and its sandbox in the actual writer checkout.
pub(super) fn preflight(host: &Host, codex: &Path, writer: &Command) -> Result<(), String> {
    preflight_with(host, codex, writer, pg_worker_core::host_command::capture)
}

/// Run native preflight through the supplied, bounded process boundary.
fn preflight_with(
    host: &Host,
    codex: &Path,
    writer: &Command,
    mut capture: impl FnMut(&mut Command, Duration) -> std::io::Result<std::process::Output>,
) -> Result<(), String> {
    probe_writes(host, codex, writer, &mut capture)?;
    let mut command = pg_worker_core::writer_families::python_command(host.python_src.as_deref());
    command
        .current_dir(&host.cwd)
        .env("PATH", &host.tool_path)
        .args(["-c", "import sys; from plangraph.spawner.launch_spec import native_codex_preflight; sys.exit(native_codex_preflight(sys.argv[1:]))"])
        .arg(codex)
        .arg(&host.state);
    for option in sandbox_options(writer) {
        command.arg("-c").arg(option);
    }
    let output = capture(&mut command, Duration::from_secs(1500))
        .map_err(|error| format!("preflight_shell: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr
        .lines()
        .find(|line| line.starts_with("preflight_"))
        .unwrap_or("preflight_shell: native preflight process failed")
        .to_owned())
}

/// Honor the selected Codex home's unattended policy on fresh and resumed turns.
fn check_approval(writer: &Command) -> Result<(), String> {
    let setting = |name: &str| {
        writer
            .get_envs()
            .find(|(key, _)| *key == name)
            .map_or_else(
                || std::env::var_os(name),
                |(_, value)| value.map(ToOwned::to_owned),
            )
            .filter(|value| !value.is_empty())
    };
    let codex_home = setting("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            setting("HOME")
                .or_else(|| setting("USERPROFILE"))
                .map(|home| std::path::PathBuf::from(home).join(".codex"))
        })
        .ok_or("preflight_approval: Codex settings home is unavailable")?;
    if !pg_worker_core::host_readiness::unattended_codex_approval(&codex_home) {
        return Err(
            "preflight_approval: the unattended writer requires approval_policy=never".into(),
        );
    }
    Ok(())
}

/// Probe actual Git and Cargo directories under the same workspace-write policy.
pub(super) fn probe_writes(
    host: &Host,
    codex: &Path,
    writer: &Command,
    capture: &mut impl FnMut(&mut Command, Duration) -> std::io::Result<std::process::Output>,
) -> Result<(), String> {
    check_approval(writer)?;
    if host.lab.enabled {
        return Ok(());
    }
    let git_dirs = crate::native_writer_sandbox::git_dirs(&host.cwd, Some(&host.tool_path))
        .map_err(|error| format!("preflight_write: git: {error}"))?;
    let mut probe = host.command(codex);
    probe
        .env_clear()
        .envs(
            writer
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .current_dir(&host.cwd)
        .arg("sandbox");
    for flag in sandbox_options(writer) {
        probe.arg("-c").arg(flag);
    }
    let executable =
        std::env::current_exe().map_err(|error| format!("preflight_write: {error}"))?;
    probe
        .args(["-c", "approval_policy=never", "--"])
        .arg(executable)
        .arg("--child-check-writes");
    for path in git_dirs
        .iter()
        .cloned()
        .chain(std::iter::once(git_dirs[0].join("objects")))
    {
        probe.arg("git").arg(path);
    }
    probe.arg("temp").arg(std::env::temp_dir());
    let mut cargo = false;
    for (name, value) in writer.get_envs() {
        let Some(path) = value else {
            continue;
        };
        if name == "CARGO_TARGET_DIR" {
            cargo = true;
            probe.arg("cargo").arg(path);
        } else if name == "UV_CACHE_DIR" || name == "UV_PYTHON_INSTALL_DIR" {
            probe.arg("uv").arg(path);
        }
    }
    if !cargo {
        return Err("preflight_write: cargo target missing from writer environment".into());
    }
    let output = capture(&mut probe, Duration::from_secs(30))
        .map_err(|error| format!("preflight_write: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr
        .lines()
        .find(|line| line.starts_with("preflight_write:"))
        .unwrap_or("preflight_write: Codex sandbox could not complete the write probe")
        .into())
}

/// Exercise create/remove in each named directory from inside the Codex sandbox.
pub(crate) fn child_check_writes(args: &[String]) -> Result<(), String> {
    let (pairs, remainder) = args.as_chunks::<2>();
    if pairs.is_empty() || !remainder.is_empty() {
        return Err("preflight_write: invalid probe targets".into());
    }
    let targets = pairs
        .iter()
        .map(|[kind, path]| (kind.as_str(), Path::new(path)));
    for (kind, path) in targets.clone() {
        if !matches!(kind, "git" | "cargo" | "uv" | "temp") || !path.is_absolute() {
            return Err("preflight_write: invalid probe target".into());
        }
    }
    write_probe_targets(targets)
}

#[cfg(all(test, unix))]
#[path = "native_writer_preflight_tests.rs"]
mod preflight_tests;
