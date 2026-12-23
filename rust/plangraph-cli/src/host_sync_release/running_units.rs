//! Restart or name the running user services that still execute a program the release replaced.
use super::{
    binary_dir,
    restart_plan::{restart_unit, Restarter, SystemctlUser},
    units::query,
};
use crate::land::deploy_host::{RealSys, Sys};
use chrono::Timelike;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const KEEPER: &str = "plangraph-keeper.service";
const FEEDER: &str = "pg-feeder.service";
const SPAWNER: &str = "pg-spawnd";
const DELETED: &[u8] = b" (deleted)";

/// The programs the active release installed and where to look for processes running them.
pub(super) struct Installed<'a> {
    pub(super) proc: &'a Path,
    pub(super) bin: &'a Path,
    pub(super) names: BTreeSet<&'a str>,
}

impl Installed<'_> {
    /// The installed program a process still executes after its file was replaced.
    pub(super) fn replaced(&self, pid: u32) -> io::Result<Option<String>> {
        let link = match fs::read_link(self.proc.join(pid.to_string()).join("exe")) {
            Ok(link) => link,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(path) = link.as_os_str().as_encoded_bytes().strip_suffix(DELETED) else {
            return Ok(None);
        };
        // SAFETY: the bytes are an `OsStr` encoding cut before an ASCII suffix.
        let path = PathBuf::from(unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(path) });
        let bin = fs::canonicalize(self.bin).unwrap_or_else(|_| self.bin.to_path_buf());
        Ok(path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| path.parent() == Some(&bin) && self.names.contains(name))
            .map(str::to_owned))
    }
}

/// No service is restarted around the full hour, when the hourly jobs run.
fn restart_window(minute: u32) -> bool {
    (6..58).contains(&minute)
}

struct Service {
    unit: String,
    pid: u32,
    /// Started for one run, such as a writer: restarting it would start that run again.
    transient: bool,
}

/// Read the main process of every running user service.
fn running(sys: &dyn Sys) -> io::Result<Vec<Service>> {
    let (listed, text) = query(
        sys,
        &[
            "list-units",
            "--type=service",
            "--state=running",
            "--plain",
            "--full",
            "--no-legend",
            "--no-pager",
        ],
    )?;
    if !listed {
        return Err(io::Error::other("cannot list the running user services"));
    }
    let units: Vec<&str> = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            match fields.next()? {
                "●" | "×" => fields.next(),
                unit => Some(unit),
            }
        })
        .filter(|unit| super::restart_plan::valid_unit(unit))
        .collect();
    if units.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["show", "--property=Id,MainPID,Transient", "--"];
    args.extend(units);
    let (shown, text) = query(sys, &args)?;
    if !shown {
        return Err(io::Error::other("cannot read the running user services"));
    }
    Ok(text
        .split("\n\n")
        .filter_map(|block| {
            let value = |key| block.lines().find_map(|line| line.strip_prefix(key));
            let pid = value("MainPID=")?.trim().parse().ok()?;
            (pid != 0).then(|| Service {
                unit: value("Id=").unwrap_or_default().trim().to_owned(),
                pid,
                transient: value("Transient=").is_some_and(|value| value.trim() == "yes"),
            })
        })
        .collect())
}

/// Restart each service that is safe to restart and describe the ones still on a replaced program.
pub(super) fn reconcile(
    sys: &dyn Sys,
    installed: &Installed<'_>,
    minute: u32,
    restarter: &mut dyn Restarter,
) -> io::Result<Vec<String>> {
    let mut not_live = Vec::new();
    for Service {
        unit,
        pid,
        transient,
    } in running(sys)?
    {
        let Some(program) = installed.replaced(pid)? else {
            continue;
        };
        let reason = if unit == KEEPER {
            Some("the Keeper is not restarted by this rule".to_owned())
        } else if unit == FEEDER {
            Some("the feeder is not restarted by this rule".to_owned())
        } else if program == SPAWNER {
            Some("a spawner is not restarted by this rule, its writers may be running".to_owned())
        } else if transient {
            Some("a transient run is not restarted".to_owned())
        } else if !restart_window(minute) {
            Some("not restarted between minute 58 and minute 05".to_owned())
        } else {
            match restart_unit(pid, installed.bin, &unit, restarter) {
                Err(error) => Some(error),
                Ok(()) => {
                    let mut still = false;
                    for service in running(sys)?.iter().filter(|row| row.unit == unit) {
                        still |= installed.replaced(service.pid)?.is_some();
                    }
                    if !still {
                        println!("RESTARTED {unit} on the installed {program}");
                    }
                    still.then(|| "still on the replaced program after its restart".to_owned())
                }
            }
        };
        if let Some(reason) = reason {
            not_live.push(format!("NOT LIVE {unit} ({reason})"));
        }
    }
    Ok(not_live)
}

/// Fail the cycle while a running service still executes a program this release replaced.
pub(super) fn check(home: &Path, release: &serde_json::Value) -> Result<(), String> {
    let bin = binary_dir(home);
    let installed = Installed {
        proc: Path::new("/proc"),
        bin: &bin,
        names: release["binaries"]
            .as_object()
            .into_iter()
            .flat_map(|binaries| binaries.keys().map(String::as_str))
            .collect(),
    };
    let minute = chrono::Utc::now().minute();
    let not_live = reconcile(&RealSys, &installed, minute, &mut SystemctlUser)
        .map_err(|error| format!("cannot verify the running services: {error}"))?;
    if not_live.is_empty() {
        Ok(())
    } else {
        Err(not_live.join("; "))
    }
}

#[cfg(all(test, unix))]
#[path = "running_units_tests.rs"]
mod tests;
