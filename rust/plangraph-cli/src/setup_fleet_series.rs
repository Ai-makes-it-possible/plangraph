//! Install the fleet sampler shipped beside the release CLI and inspect its published evidence.
use super::{oversight::configure_units, Mode};
use crate::{
    atomic,
    deploy_manifest::{
        systemd::{HostSystemctl, Properties, Systemctl},
        Scope,
    },
};
use pg_worker_core::{admission, fleet_collect, fleet_series, hosts::HostRegistry};
use std::{env, fs, io, os::unix::fs::PermissionsExt, path::Path};

const COMPONENT: &str = "pg-fleet-series";
const SOURCES: [(&str, &str); 2] = [
    (
        "pg-fleet-series.service",
        include_str!("../../../deploy/systemd/pg-fleet-series.service"),
    ),
    (
        "pg-fleet-series.timer",
        include_str!("../../../deploy/systemd/pg-fleet-series.timer"),
    ),
];

/// Install the binary before activating its unit, or report each drift on this computer.
pub(super) fn run(
    home: &Path,
    registry: &HostRegistry,
    mode: Mode,
    report: &mut (i32, Vec<String>),
) {
    let mut rows = Vec::new();
    let program = install_program(home, mode);
    let eligible_to_apply = mode != Mode::Apply || program.is_ok();
    let program_current = matches!(program, Ok("ok"));
    match program {
        Ok(status) => rows.push(format!("{COMPONENT} .local/bin/{COMPONENT} {status}")),
        Err(error) => {
            report.0 = 2;
            rows.push(format!("{COMPONENT} program {error}"));
        }
    }
    if eligible_to_apply
        && !(mode == Mode::Apply && program_current && units_current(home, &mut rows))
    {
        if let Err(error) = configure_units(home, mode, &mut rows, COMPONENT, &SOURCES) {
            report.0 = 2;
            rows.push(format!("{COMPONENT} {error}"));
        }
    }
    if mode == Mode::Check {
        if rows.iter().any(|row| row.ends_with(" drift")) {
            report.0 = report.0.max(1);
        }
        check_readings(home, registry, report);
    }
    let here = registry.self_host().id.as_str();
    report
        .1
        .extend(rows.into_iter().map(|row| format!("{here} {row}")));
}

/// Skip activation only when the installed units and the systemd manager agree.
fn units_current(home: &Path, rows: &mut Vec<String>) -> bool {
    let mut checked = Vec::new();
    if configure_units(home, Mode::Check, &mut checked, COMPONENT, &SOURCES).is_err()
        || checked.iter().any(|row| row.ends_with(" drift"))
        || !SOURCES.iter().all(|(unit, _)| {
            HostSystemctl.show(Scope::User, unit).is_ok_and(|text| {
                let props = Properties::parse(&text);
                props.get("NeedDaemonReload") == Some("no")
                    && if unit.ends_with(".timer") {
                        props.get("ActiveState") == Some("active")
                    } else {
                        props.get("Result") == Some("success")
                    }
            })
        })
    {
        return false;
    }
    rows.extend(checked);
    true
}

/// Install a staged release executable, using the same binary path the service invokes.
fn install_program(home: &Path, mode: Mode) -> io::Result<&'static str> {
    let target = home.join(".local/bin").join(COMPONENT);
    super::refuse_symlinks(home, &target).map_err(io::Error::other)?;
    let installed = executable(&target)?;
    if mode == Mode::Check {
        return Ok(if installed { "ok" } else { "drift" });
    }
    let source = env::current_exe()?.with_file_name(COMPONENT);
    if !executable(&source)? {
        return if installed {
            Ok("ok")
        } else {
            Err(io::Error::other(
                "release executable unavailable beside plangraph",
            ))
        };
    }
    if installed && same_program(&source, &target)? {
        return Ok("ok");
    }
    if mode == Mode::Apply {
        fs::create_dir_all(target.parent().expect("program directory"))?;
        let _lock = atomic::lock(&target)?;
        if executable(&target)? && same_program(&source, &target)? {
            return Ok("ok");
        }
        let mut input = fs::File::open(source)?;
        atomic::publish_executable_with(&target, |file| io::copy(&mut input, file).map(|_| ()))?;
    }
    Ok(if installed { "updated" } else { "installed" })
}

/// A staged release may contain a separate copy of the installed executable.
fn same_program(source: &Path, target: &Path) -> io::Result<bool> {
    Ok(fs::canonicalize(source)? == fs::canonicalize(target)?
        || fs::metadata(source)?.len() == fs::metadata(target)?.len()
            && fs::read(source)? == fs::read(target)?)
}

/// An absent executable is drift. Unsafe or unreadable paths are an error.
fn executable(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => Ok(metadata.permissions().mode() & 0o100 != 0),
        Ok(_) => Err(io::Error::other("expected a regular executable file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Report stale, missing, invalid and unreachable last rows for the placement roster.
fn check_readings(home: &Path, registry: &HostRegistry, report: &mut (i32, Vec<String>)) {
    let env_file = env::var_os("PLANGRAPH_ENV_FILE").map_or_else(
        || home.join(".config/plangraph/plangraph.env"),
        std::path::PathBuf::from,
    );
    let settings = match crate::env::configured(&env_file, env::vars()) {
        Ok(settings) => settings,
        Err(reason) => {
            report.0 = 2;
            report
                .1
                .push(format!("{COMPONENT} {} {reason}", registry.self_host().id));
            return;
        }
    };
    let dir = fleet_collect::state_path(home, |key| {
        settings.get(key).map(|value| value.as_str().into())
    })
    .join("fleet");
    let now = fleet_collect::now();
    for host in fleet_collect::workers(registry) {
        let result = fleet_series::read(&dir.join(format!("{}.ndjson", host.id)))
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    "missing"
                } else {
                    "history unreadable"
                }
                .to_owned()
            })
            .and_then(|mut rows| {
                rows.pop()
                    .filter(|row| row.host == host.id)
                    .ok_or_else(|| "missing or identity mismatch".to_owned())
            })
            .and_then(|row| {
                admission::reading_age(now, row.ts)?;
                row.reachable
                    .then_some(())
                    .ok_or_else(|| "host unreachable".to_owned())
            });
        let status = result.err().map_or_else(
            || "ok".into(),
            |reason| {
                report.0 = report.0.max(1);
                reason
            },
        );
        report
            .1
            .push(format!("{COMPONENT} {} reading {status}", host.id));
    }
}
