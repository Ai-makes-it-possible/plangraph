use crate::{
    host_command, host_probe::HostProbe, hosts::HostEntry, lockfile,
    run::record_io::ensure_private_dir,
};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

/// Read a bounded target command. Its own deadline ends it even if the SSH client disappears.
pub(super) fn remote(host: &HostEntry) -> Option<HostProbe> {
    let route = host.ssh_route()?;
    let template = host_command::ssh(&route).ok()?;
    let mut command = Command::new(template.get_program());
    command
        .stdin(Stdio::null())
        .args(template.get_args().map(|arg| {
            if arg == "ConnectTimeout=5" {
                OsStr::new("ConnectTimeout=3")
            } else {
                arg
            }
        }));
    if let Some(distro) = host.wsl_distro.as_deref() {
        command
            .args(host_command::wsl_exec(distro, host.env.get("PATH").map(String::as_str)).ok()?);
    } else {
        command.arg(r#"PATH="$HOME/.local/bin:$PATH""#);
    }
    command.args([
        "timeout",
        "--signal=KILL",
        "4s",
        "pg-spawnd",
        "probe",
        "--json",
        "--host-id",
        &host.id,
    ]);
    let output =
        host_command::capture_with_stdout_limit(&mut command, Duration::from_secs(5), 32 * 1024)
            .ok()?;
    output
        .status
        .success()
        .then(|| serde_json::from_slice(&output.stdout).ok())
        .flatten()
}

/// Serialize log appends so concurrent choices produce whole private JSON lines.
pub(super) fn append(state: &Path, extra_log: Option<&Path>, line: &Value) -> io::Result<()> {
    let folder = state.join("placement");
    ensure_private_dir(&folder)?;
    let _lock = lockfile::lock_private(&folder.join("decisions.lock"), Duration::from_secs(2))
        .map_err(io::Error::other)?;
    let path = folder.join("decisions.jsonl");
    write(&path, line)?;
    if let Some(extra) = extra_log.filter(|extra| *extra != path) {
        write(extra, line)?;
    }
    Ok(())
}

/// Append a line to a private, regular file, checking the opened descriptor.
fn write(path: &Path, line: &Value) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("placement log must be a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.nlink() != 1 || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::other("placement log must be privately owned"));
        }
        if metadata.permissions().mode() & 0o777 != 0o600 {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
    }
    writeln!(file, "{line}")
}
