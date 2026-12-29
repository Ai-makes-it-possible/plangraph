//! Live resource placement for seats in the existing spawner command.
use pg_worker_core::{
    admission::{live, RunClass},
    host_command,
    host_profile::{DriveRole, HostProfile},
    hosts::{HostEntry, HostRegistry, HostsError},
    remote_steps::expand_home,
    writer_start::{Drives, Unbuilt},
};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// Run the shared chooser and print the ordinary placement receipt.
pub(super) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let (class, log) = match args {
        [flag, class] if flag == "--class" => (class, None),
        [flag, class, file, path] if flag == "--class" && file == "--log" => (class, Some(path)),
        _ => return Err("usage: pg-spawnd place --live --class CLASS [--log FILE]".into()),
    };
    let class = serde_json::from_value(serde_json::Value::String(class.clone()))
        .map_err(|_| "unknown seat class")?;
    let (request, choice) = live::choose(
        &crate::worker_liveness::registry()?,
        class,
        false,
        run_probe,
    )?;
    super::print_choice(out, log, request, choice)
}

/// Answer a target probe under the receiving registry's identity.
pub(super) fn sample(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let registry = crate::worker_liveness::registry()?;
    let host = registry.self_host();
    if args != [host.id.as_str()] {
        return Err("placement probe host mismatch".into());
    }
    let state = PathBuf::from(expand_home(&host.state_dir));
    let (checkout, profile) = target_profile(host)?;
    let others = crate::records::unbuilt_writers(&state, None)?;
    let sample = live::Sample::measure(host, &checkout, profile.as_ref(), &others)?;
    serde_json::to_writer(&mut *out, &sample).map_err(|e| e.to_string())?;
    writeln!(out).map_err(|e| e.to_string())
}

/// Resolve the profile through the receiver's registered product checkout.
fn target_profile(host: &HostEntry) -> Result<(PathBuf, Option<HostProfile>), String> {
    let repo = host
        .repo("plangraph")
        .ok_or("placement product checkout unavailable")?;
    let checkout = PathBuf::from(expand_home(&repo.root));
    let path = HostProfile::path_in(&checkout, &host.id);
    let profile = path
        .try_exists()
        .map_err(|_| "placement profile unavailable")?
        .then(|| HostProfile::load(&path))
        .transpose()?;
    if profile
        .as_ref()
        .is_some_and(|profile| profile.host != host.id)
    {
        return Err("placement profile host mismatch".into());
    }
    Ok((checkout, profile))
}

/// Recheck the destination's exact reservation before the native start publishes it.
pub(crate) fn recheck(
    record: &mut Value,
    others: &[Unbuilt],
    drives: &Drives,
    default: &Path,
) -> Result<(), String> {
    let registry = match HostRegistry::load(&crate::worker_liveness::registry_path()?) {
        Ok(registry) => registry,
        Err(HostsError::Io(error)) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let local = registry.self_host();
    if record["host"] != local.id || local.repo("plangraph").is_none() {
        return Ok(());
    }
    let (checkout, profile) = target_profile(local)?;
    let Some(profile) = profile.filter(|p| !p.drives_for(DriveRole::Build).is_empty()) else {
        return Ok(());
    };
    let fallback = (drives.work.is_none() && profile.drives_for(DriveRole::Worktree).is_empty())
        .then(|| default.parent().unwrap_or(default));
    let (_, choice) = live::choose(&registry, RunClass::Writer, true, |host, _| {
        live::Sample::measure(host, &checkout, Some(&profile), others)
            .map(|sample| sample.for_reservation(drives, fallback))
    })?;
    if !record["placement"].is_object() {
        record["placement"] = json!({});
    }
    record["placement"]["target_resources"] = json!(choice);
    choice.host.map(|_| ()).ok_or_else(|| {
        choice
            .refusals
            .into_iter()
            .next()
            .map_or(choice.reason, |r| r.reason)
    })
}
/// Execute one probe with bounded output and preserve transport failures as readable refusals.
fn run_probe(host: &HostEntry, local: bool) -> Result<live::Sample, String> {
    let mut cmd = if local {
        Command::new(std::env::current_exe().map_err(|_| "local placement probe unavailable")?)
    } else {
        let mut cmd = crate::worker_liveness::remote(host)?;
        if host.os == pg_worker_core::hosts::Os::Linux {
            if host.wsl_distro.is_none() {
                cmd.arg(r#"PATH="$HOME/.local/bin:$PATH""#);
            }
            cmd.args(["timeout", "--signal=KILL", "4s"]);
        }
        cmd.arg("pg-spawnd");
        cmd
    };
    cmd.args(["place", "--sample", &host.id]);
    let output =
        host_command::capture_with_stdout_limit(&mut cmd, Duration::from_secs(5), 64 * 1024)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::TimedOut {
                    "placement probe timed out"
                } else {
                    "placement probe unavailable"
                }
            })?;
    if !output.status.success() {
        return Err(match output.status.code() {
            Some(124 | 137) => "placement probe timed out",
            _ => "placement probe returned no sample",
        }
        .into());
    }
    serde_json::from_slice(&output.stdout).map_err(|_| "invalid placement probe reply".into())
}
