use pg_worker_core::{
    cargo_build_target,
    codex_denial::{read_denial_child, READ_DENIAL_CHILD},
    disk_runtime::{disk_space, DiskSpace},
    host_profile::HostProfile,
    host_readiness::{self, Native, Record, Report, WRITER_SANDBOX},
    hosts::HostRegistry,
};

const RELEASE_SCRATCH_MIN_BYTES: u64 = 10 * (1 << 30);

/// Reserve a minimum of free space for release-install and build scratch.
fn scratch_capacity(
    root: &Path,
    measure: impl FnOnce(&Path) -> io::Result<DiskSpace>,
) -> Result<(), String> {
    let space = measure(root).map_err(|error| format!("tmp_low: {}: {error}", root.display()))?;
    if space.meets_floor(RELEASE_SCRATCH_MIN_BYTES, 0) {
        return Ok(());
    }
    Err(format!(
        "tmp_low: {} has {} bytes free; release scratch needs {} bytes",
        root.display(),
        space.free,
        RELEASE_SCRATCH_MIN_BYTES
    ))
}
use std::{
    env, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
/// Prepare a standalone clone or report readiness for the selected host.
fn run(mut args: impl Iterator<Item = String>, out: &mut impl io::Write) -> io::Result<bool> {
    let first = args.next();
    if first.as_deref() == Some(READ_DENIAL_CHILD) {
        read_denial_child(&args.collect::<Vec<_>>(), out)?;
        return Ok(true);
    }
    if first.as_deref() == Some("--child-start") {
        return Ok(true);
    }
    if first.as_deref() == Some("--child-commit") {
        host_readiness::commit_child(&env::current_dir()?)?;
        return Ok(true);
    }
    if first.as_deref() == Some("--clone-writer") {
        let paths: Vec<_> = args.collect();
        let [source, destination] = paths.as_slice() else {
            return Err(io::Error::other(
                "usage: pg-host-readiness --clone-writer SOURCE DESTINATION",
            ));
        };
        host_readiness::clone_writer_checkout(Path::new(source), Path::new(destination))?;
        return Ok(true);
    }
    let mut project = env::current_dir()?;
    let mut json = false;
    let mut credential_probe = false;
    let mut sandbox = WRITER_SANDBOX.to_string();
    let mut registry = None;
    let mut profile = None;
    let mut state = None;
    let mut codex = PathBuf::from("codex");
    let mut scratch_root = env::temp_dir();
    let mut args = first.into_iter().chain(args);
    while let Some(flag) = args.next() {
        if flag == "--json" {
            json = true;
            continue;
        }
        if flag == "--credential-probe" {
            credential_probe = true;
            continue;
        }
        let value = args
            .next()
            .ok_or_else(|| io::Error::other("missing option value"))?;
        match flag.as_str() {
            "--project" => project = value.into(),
            "--profile" => profile = Some(PathBuf::from(value)),
            "--registry" => registry = Some(PathBuf::from(value)),
            "--state" => state = Some(PathBuf::from(value)),
            "--sandbox" => sandbox = value,
            "--codex" => codex = value.into(),
            "--scratch-root" => scratch_root = value.into(),
            _ => return Err(io::Error::other("unknown option")),
        }
    }
    if !host_readiness::valid_sandbox(&sandbox) {
        return Err(io::Error::other("invalid sandbox mode"));
    }
    let project = std::path::absolute(project)?;
    if credential_probe {
        if json {
            return Err(io::Error::other(
                "--json cannot be combined with --credential-probe",
            ));
        }
        if sandbox != WRITER_SANDBOX || registry.is_some() || state.is_some() || profile.is_some() {
            return Err(io::Error::other(
                "credential probe expects the native writer profile",
            ));
        }
        let native = Native {
            project,
            codex,
            executable: env::current_exe()?,
            tool_path: None,
        };
        if !native.credential_probe(&std::path::absolute(scratch_root)?)? {
            return Err(io::Error::other("native writer read denial is not enabled"));
        }
        out.write_all(b"CONFIG-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED\n")?;
        return Ok(true);
    }
    let home = env::var_os("CODEX_HOME")
        .filter(|home| !home.is_empty())
        .map(|home| project.join(home))
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".codex")))
        .ok_or_else(|| io::Error::other("CODEX_HOME or HOME required"))?;
    let destination = match (registry, state) {
        (Some(registry), Some(state)) => {
            let registry = HostRegistry::load(&registry).map_err(io::Error::other)?;
            Some((registry.self_host().id.clone(), state))
        }
        (None, None) => None,
        _ => {
            return Err(io::Error::other(
                "--registry and --state must be provided together",
            ))
        }
    };
    let build = cargo_build_target::preview();
    let worktree = pg_worker_core::work_disks::worktree_disk();
    let hook_allowlist = env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|config| config.join("plangraph/codex-hook-allowlist.json"));
    let mut disk_errors: Vec<_> = [build.as_ref().err(), worktree.as_ref().err()]
        .into_iter()
        .flatten()
        .map(ToString::to_string)
        .collect();
    disk_errors.extend(scratch_capacity(&scratch_root, disk_space).err());
    let settings = || {
        host_readiness::settings_with_hook_allowlist(
            &home,
            &project,
            sandbox.clone(),
            hook_allowlist.as_deref(),
        )
        .map_err(|_| "readiness configuration unavailable".into())
    };
    let mut report = match disk_errors.is_empty().then(settings) {
        Some(Ok(settings)) => {
            let scratch = tempfile::tempdir_in(scratch_root)?;
            let mut runner = Native {
                project: project.clone(),
                codex,
                executable: env::current_exe()?,
                tool_path: None,
            };
            host_readiness::check(&settings, scratch.path(), &mut runner)
        }
        Some(Err(error)) => Report {
            errors: vec![error],
            ..Report::default()
        },
        None => Report {
            errors: disk_errors,
            ..Report::default()
        },
    };
    report.errors.extend(
        pg_worker_core::env_check::cargo_readiness(&project)
            .into_iter()
            .map(|failure| failure.0),
    );
    let profile = profile.or_else(|| {
        let (host, _) = destination.as_ref()?;
        let path = HostProfile::path_in(&project, host);
        path.is_file().then_some(path)
    });
    if let Some(path) = profile {
        let profile = HostProfile::load(&path).map_err(io::Error::other)?;
        if destination
            .as_ref()
            .is_some_and(|(host, _)| *host != profile.host)
        {
            return Err(io::Error::other(
                "host profile does not match the readiness host",
            ));
        }
        let home = env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other("HOME required for drive readiness"))?;
        report.profile_drift = profile
            .drift(&|drive| drive.local_free_gb(&home))
            .iter()
            .map(ToString::to_string)
            .collect();
    }
    report.cargo_build = build.ok();
    report.postgres_test_fixture = Some(pg_worker_core::test_postgres::local_status(&project));
    if let Some((host, state)) = destination {
        Record {
            host,
            sandbox,
            checked_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_secs(),
            errors: report.errors.clone(),
            profile_drift: report.profile_drift.clone(),
            sandbox_status: report.sandbox_status.clone(),
            postgres_test_fixture: report.postgres_test_fixture,
        }
        .save(&state)?;
    }
    if json {
        writeln!(out, "{}", json_report(&report)?)?;
        return Ok(true);
    }
    writeln!(out, "{}", postgres_status_line(&report))?;
    for finding in &report.profile_drift {
        writeln!(out, "DRIFT {finding}")?;
    }
    let sandbox_refusal = report.sandbox_status.refusal();
    let ready = readiness_ok(&report);
    if ready {
        writeln!(out, "READY")?;
    }
    for error in report.errors.iter().chain(sandbox_refusal.iter()) {
        writeln!(out, "MISSING {error}")?;
    }
    Ok(ready)
}
/// Publish the same fixed fixture category in text as in the JSON record.
fn postgres_status_line(report: &Report) -> String {
    format!(
        "postgres_test_fixture {}",
        report
            .postgres_test_fixture
            .map_or("unknown", |status| status.label())
    )
}

fn main() -> std::process::ExitCode {
    match run(env::args().skip(1), &mut io::stdout().lock()) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("MISSING readiness configuration: {e}");
            1
        }
    }
    .into()
}

/// Encode readiness and all its diagnostics for machine consumers.
fn json_report(report: &Report) -> serde_json::Result<serde_json::Value> {
    let mut payload = serde_json::to_value(report)?;
    payload["ok"] = serde_json::Value::Bool(readiness_ok(report));
    Ok(payload)
}

/// Apply the same readiness criteria to both output formats.
fn readiness_ok(report: &Report) -> bool {
    report.errors.is_empty()
        && report.profile_drift.is_empty()
        && report.sandbox_status.refusal().is_none()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod postgres {
        include!("pg-host-readiness/postgres_tests.rs");
    }

    use super::*;
    use pg_worker_core::disk_runtime::DiskSpace;

    /// Readiness reports insufficient bytes on the scratch filesystem.
    #[test]
    fn readiness_reports_tmp_low_below_the_release_floor() {
        let root = Path::new("fixture-scratch");
        let gib = 1_u64 << 30;
        for (free, expected) in [(9 * gib, true), (10 * gib, false)] {
            let check = scratch_capacity(root, |path| {
                assert_eq!(path, root);
                Ok(DiskSpace {
                    free,
                    total: 16 * gib,
                })
            });
            assert_eq!(check.is_err(), expected);
            if let Err(error) = check {
                assert!(error.starts_with("tmp_low:"), "{error}");
                assert!(error.contains(&free.to_string()), "{error}");
            }
        }
    }
}

#[cfg(test)]
#[test]
fn round2_json_and_text_readiness_refuse_drive_drift() {
    let report = Report {
        profile_drift: vec!["drive missing".into()],
        sandbox_status: host_readiness::SandboxStatus::from_probe(Ok(())),
        ..Default::default()
    };
    assert!(!readiness_ok(&report));
    assert_eq!(json_report(&report).unwrap()["ok"], false);
}
