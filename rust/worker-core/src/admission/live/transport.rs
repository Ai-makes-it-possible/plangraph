use super::{ledger, unix_ms, Choice, Request, RunClass};
use crate::run::record::valid_run_id;
use crate::{
    host_command,
    host_probe::{HostProbe, ProbeVolumes},
    hosts::HostEntry,
    lockfile,
    run::record_io::ensure_private_dir,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

/// Sample the local host using the placement caller's registry and optional pinned checkout.
pub fn local_probe(id: &str, volumes: ProbeVolumes<'_>, registry_path: &Path) -> Option<HostProbe> {
    let program = crate::env_check::find_cli("pg-spawnd", std::env::var_os("PATH").as_deref())
        .or_else(|| std::env::current_exe().ok())?;
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .env("PLANGRAPH_PROBE_REGISTRY", registry_path)
        .args(["probe", "--json"]);
    probe_volumes(&mut command, volumes)?;
    command.args(["--host-id", id]);
    let output =
        host_command::capture_with_stdout_limit(&mut command, Duration::from_secs(5), 32 * 1024)
            .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

/// Read a bounded target command. Its own deadline ends it even if the SSH client disappears.
pub(super) fn remote(host: &HostEntry, volumes: ProbeVolumes<'_>) -> Option<HostProbe> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut output = remote_output(host, volumes, deadline)?;
    let legacy_seat_probe = matches!(volumes, ProbeVolumes::SeatWorkRoot)
        && !output.status.success()
        && String::from_utf8_lossy(&output.stderr).contains("unknown or duplicate flag");
    if legacy_seat_probe {
        output = remote_output(host, ProbeVolumes::Configured, deadline)?;
    }
    if !output.status.success() {
        return None;
    }
    let mut probe: HostProbe = serde_json::from_slice(&output.stdout).ok()?;
    if legacy_seat_probe {
        probe.work_free_bytes = None;
        probe.work_drive = None;
        probe.work_floor_bytes = None;
    }
    Some(probe)
}

/// Run one probe attempt within the remote sample's shared deadline.
fn remote_output(host: &HostEntry, volumes: ProbeVolumes<'_>, deadline: Instant) -> Option<Output> {
    let remaining = deadline.checked_duration_since(Instant::now())?;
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
    ]);
    probe_volumes(&mut command, volumes)?;
    command.args(["--host-id", &host.id]);
    host_command::capture_with_stdout_limit(&mut command, remaining, 32 * 1024).ok()
}

fn probe_volumes(command: &mut Command, volumes: ProbeVolumes<'_>) -> Option<()> {
    match volumes {
        ProbeVolumes::Configured => {}
        ProbeVolumes::Checkout(path) => {
            command.args(["--work-cwd", &URL_SAFE_NO_PAD.encode(path.to_str()?)]);
        }
        ProbeVolumes::SeatWorkRoot => {
            command.arg("--seat-work-root");
        }
        ProbeVolumes::ResourcesOnly => {
            command.arg("--resources-only");
        }
    }
    Some(())
}

/// Reserve the confirmed origin choice and attempt to publish its receipt.
pub fn commit(
    state: &Path,
    request: Request,
    id: &str,
    extra: Option<&Path>,
) -> io::Result<Choice> {
    let mut line = evidence(&request, id);
    let choice = ledger::reserve(state, id, request, || Ok(unix_ms()? / 1000))?;
    line["decision"] = serde_json::to_value(&choice)?;
    publish_choice(state, extra, &line);
    Ok(choice)
}

/// Record a start decision for a launcher that owns its existing dispatch and retry.
pub fn observe(
    state: &Path,
    request: &mut Request,
    observation: Observation,
) -> io::Result<Choice> {
    let choice = ledger::preview(state, request)?;
    record_observation(state, request, &choice, observation)?;
    Ok(choice)
}

/// Publish a choice that the launcher already checked against the ledger.
pub fn record_observation(
    state: &Path,
    request: &Request,
    choice: &Choice,
    observation: Observation,
) -> io::Result<()> {
    let mut line = evidence(request, &crate::run::record::new_run_id());
    line["decision"] = serde_json::to_value(choice)?;
    if matches!(observation, Observation::TargetRecheck) {
        line["target_recheck"] = Value::Bool(true);
    }
    publish_choice(state, None, &line);
    Ok(())
}

/// A destination recheck keeps its evidence without counting another start.
pub enum Observation {
    Start,
    TargetRecheck,
}

/// Record a start that failed before a complete placement decision could be written.
pub fn record_failure(state: &Path, class: RunClass, run_id: &str, reason: &str) -> io::Result<()> {
    if !valid_run_id(run_id) {
        return Err(io::Error::other("invalid placement run id"));
    }
    let line = serde_json::json!({
        "now": unix_ms()? / 1000, "class": class, "run_id": run_id,
        "decision": {"host": null, "reason": reason}, "alarm": "placement_unavailable"
    });
    append(state, None, &line)
}

/// Compare sampled coverage to the candidates this request can actually place.
fn evidence(request: &Request, id: &str) -> Value {
    let eligible = request.hosts.iter().filter(|host| host.placement_open);
    serde_json::json!({
        "now":request.now, "class":request.class, "run_id":id,
        "eligible_hosts":eligible.clone().count(),
        "measured_hosts":eligible.filter(|host| host.measured(request)).count()
    })
}

/// A receipt failure is visible to the caller without invalidating its committed choice.
fn publish_choice(state: &Path, extra: Option<&Path>, line: &Value) {
    if let Err(error) = append(state, extra, line) {
        eprintln!("WARN placement decision journal: {error}");
    }
}

/// Serialize log appends so concurrent choices produce whole private JSON lines.
fn append(state: &Path, extra_log: Option<&Path>, line: &Value) -> io::Result<()> {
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
