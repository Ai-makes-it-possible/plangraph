//! Checks the candidate makes for a rollout cycle of a CLI that predates them.
use super::health_checks::{binary_health, controller_probe, interpreter};
use super::{binary_dir, cli, policy_at};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

/// The policy of the `host-sync run` that started this process, or none for any other parent.
fn parent_policy(home: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    let parent = std::os::unix::process::parent_id();
    #[cfg(not(unix))]
    let parent = 0_u32;
    let process = PathBuf::from(format!("/proc/{parent}"));
    let line = fs::read(process.join("cmdline")).ok()?;
    let args: Vec<OsString> = line
        .strip_suffix(&[0])?
        .split(|byte| *byte == 0)
        .map(|arg| String::from_utf8_lossy(arg).into_owned().into())
        .collect();
    let verb = args
        .windows(2)
        .position(|pair| pair[0] == "host-sync" && pair[1] == "run")?;
    let (_, explicit) = cli::run_args(&args[verb + 2..])?;
    let xdg_config = super::super::Env::from_process().xdg_config_home;
    // The parent opens a relative path from its own directory, not from the checkout.
    Some(explicit.map_or_else(
        || cli::policy_path(home, xdg_config.as_deref()),
        |path| process.join("cwd").join(path),
    ))
}

/// Refuse a missing interpreter while a rollout cycle has not changed anything yet.
pub(in crate::host_sync::release) fn handoff_preflight(
    repo: &Path,
    home: &Path,
) -> Result<(), String> {
    parent_policy(home).map_or(Ok(()), |_| interpreter(repo))
}

/// The gate command, and the probes of the policy the running cycle uses.
pub(in crate::host_sync::release) fn handoff_health(
    repo: &Path,
    home: &Path,
    names: &[String],
) -> Result<(), String> {
    let config = parent_policy(home)
        .and_then(|path| policy_at(repo, &path))
        .ok_or("cannot read the host-sync policy of the running CLI")?;
    let bin = binary_dir(home);
    binary_health(repo, &bin, &[super::super::executable("plangraph")])?;
    for argv in [&config.whoami, &config.spawn] {
        controller_probe(repo, &bin, names, argv)?;
    }
    Ok(())
}
