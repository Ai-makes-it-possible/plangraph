//! Keep readiness probes on the receiving host's configured tools and transport.
use pg_worker_core::{host_command, host_profile::HostProfile};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{Seek, Write},
    path::PathBuf,
    process::Command,
    time::Duration,
};

/// Request one read-only build placement in the WSL guest and normalize its diagnostic stream.
pub(super) fn wsl_build_target(
    host: &str,
    distro: &str,
    path: &str,
    env_file: &str,
) -> Result<String, String> {
    const FAILURE: &str = "disk_low: build target probe failed";
    let path = (!path.is_empty()).then_some(path);
    let env_file = (!env_file.is_empty()).then_some(env_file);
    let mut ssh = host_command::ssh(host).map_err(|error| error.to_string())?;
    let guest = host_command::wsl_exec(distro, path).map_err(|error| error.to_string())?;
    let mut input = tempfile::tempfile().map_err(|error| error.to_string())?;
    write!(
        input,
        "{}",
        json!({
            "env_file": env_file,
            "host_env_defaults": path.is_some(),
            "steps": [{"argv": ["pg-spawnd", "host", "build-target"], "merge_stderr": true}],
        })
    )
    .and_then(|()| input.rewind())
    .map_err(|error| error.to_string())?;
    let reply = host_command::capture_with_environment(
        ssh.args(guest).args(["pg-spawnd", "steps"]).stdin(input),
        Duration::from_secs(15),
    )
    .map_err(|_| FAILURE)?;
    let stdout = String::from_utf8_lossy(&reply.stdout);
    if reply.status.success() {
        return stdout
            .lines()
            .find(|line| {
                serde_json::from_str::<pg_worker_core::cargo_build_target::Placement>(line).is_ok()
            })
            .map(str::to_owned)
            .ok_or_else(|| FAILURE.into());
    }
    let stderr = String::from_utf8_lossy(&reply.stderr);
    let detail = stdout
        .lines()
        .chain(stderr.lines())
        .find(|line| line.starts_with("disk_low:"));
    Err(if reply.status.code() == Some(2) {
        pg_worker_core::redact::redact(detail.unwrap_or(FAILURE))
    } else {
        FAILURE.into()
    })
}

/// Run the sweep with the registry self profile's Codex tools available to its children.
pub(super) fn readiness_sweep() -> Result<(), String> {
    let home = env::var("HOME").map_err(|_| "readiness-sweep requires HOME")?;
    let config = HostProfile::config_directory(&PathBuf::from(&home));
    let checkout = env::current_dir().map_err(|error| error.to_string())?;
    let mut python = Command::new("python3");
    if let Some(bin) = readiness_bin(&config, &checkout, &home)? {
        let inherited = env::var_os("PATH");
        let path = env::join_paths(
            std::iter::once(bin).chain(inherited.iter().flat_map(env::split_paths)),
        )
        .map_err(|error| format!("readiness PATH: {error}"))?;
        python.env("PATH", path);
    }
    let result = python
        .args(["-m", "plangraph.spawner.host_ready"])
        .status()
        .map_err(|error| format!("readiness-sweep Python: {error}"))?;
    if result.success() {
        return Ok(());
    }
    Err(format!("readiness-sweep exited {result}"))
}

/// Read the profile associated with registry self; legacy sweeps may have no registry.
fn readiness_bin(
    config: &std::path::Path,
    checkout: &std::path::Path,
    home: &str,
) -> Result<Option<PathBuf>, String> {
    let registry = match fs::read(config.join("hosts.json")) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .map_err(|_| "readiness-sweep registry invalid")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("readiness-sweep registry: {error}")),
    };
    let host = registry["self"]
        .as_str()
        .ok_or("readiness-sweep registry has no self")?;
    let host = registry["hosts"]
        .as_array()
        .and_then(|hosts| {
            hosts.iter().find_map(|entry| {
                let id = entry["id"].as_str()?;
                (id.eq_ignore_ascii_case(host)
                    || entry["aliases"].as_array().is_some_and(|aliases| {
                        aliases.iter().any(|alias| {
                            alias
                                .as_str()
                                .is_some_and(|alias| alias.eq_ignore_ascii_case(host))
                        })
                    }))
                .then_some(id)
            })
        })
        .unwrap_or(host);
    HostProfile::for_site(config, checkout, host)?
        .map_or(Ok(None), |profile| profile.readiness_codex_bin(home))
}
