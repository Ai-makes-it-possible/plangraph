//! Read on its own host what each release unit says about itself.
use crate::deploy_manifest::stamp::committed_blob;
use crate::deploy_manifest::systemd::Properties;
use crate::deploy_manifest::{Manifest, Scope, UnitEntry, MANIFEST_PATH};
use crate::land::deploy_run::exit_micros;
use pg_worker_core::host_command;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
    time::{Duration, UNIX_EPOCH},
};

const PROPERTIES: &str = "Id,LoadState,ActiveState,Type,Result,NeedDaemonReload,FragmentPath,ExecStart,ExecMainStartTimestamp,ExecMainExitTimestamp";
/// A hung manager must not stall the rollout or the fleet read that asks it.
const MANAGER_DEADLINE: Duration = Duration::from_secs(3);

/// Separate facts from one read of a unit; none of them stands in for another.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub(crate) struct UnitHealth {
    pub(crate) failed: bool,
    /// Whether the loaded definition is the release's; `None` when either cannot be read.
    pub(crate) current: Option<bool>,
    pub(crate) run: Run,
}

/// What the unit's process shows about the installed definition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Run {
    Proven,
    Inactive,
    TimerInactive,
    /// No good run since the installation yet.
    Pending,
    OldProcess,
    Missing,
    #[default]
    Unknown,
}

fn manager(argv: &[&str], deadline: Duration) -> Option<String> {
    let (program, args) = argv.split_first()?;
    let bytes = host_command::output(Command::new(program).args(args), deadline).ok()?;
    String::from_utf8(bytes).ok()
}

/// Asks the manager for the output of one command line.
type Systemctl<'a> = dyn Fn(&[&str]) -> Option<String> + 'a;

/// One `systemctl show` for every unit of a manager; a unit it does not answer for stays absent.
fn show(systemctl: &Systemctl, scope: Scope, units: &[&str]) -> BTreeMap<String, String> {
    let mut argv = vec!["env", "TZ=UTC", "systemctl"];
    if scope == Scope::User {
        argv.push("--user");
    }
    argv.extend(["show", "-p", PROPERTIES, "--"]);
    argv.extend(units);
    let Some(text) = systemctl(&argv) else {
        return BTreeMap::new();
    };
    text.split("\n\n")
        .filter_map(|block| {
            let id = Properties::parse(block).get("Id")?.to_owned();
            Some((id, block.to_owned()))
        })
        .collect()
}

fn written(file: &Path) -> Option<u64> {
    let modified = fs::metadata(file).and_then(|meta| meta.modified()).ok()?;
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// Whether the main process started after every one of `files` was written.
fn started_after(props: &Properties<'_>, files: &[&Path]) -> Option<bool> {
    let start = props.get("ExecMainStartTimestamp").and_then(exit_micros)?;
    let mut last = 0;
    for file in files {
        last = last.max(written(file)?);
    }
    // systemd prints whole seconds, so a start in the writing's own second does not count.
    Some(start > 0 && start as u64 / 1_000_000 > last)
}

/// The program of `ExecStart`, as the manager resolved it.
fn program<'a>(props: &Properties<'a>) -> Option<&'a Path> {
    let (_, rest) = props.get("ExecStart")?.split_once("path=")?;
    Some(Path::new(rest.split_once(" ;")?.0))
}

/// Whether the last run started after the installed definition was written and succeeded.
fn ran_well(props: &Properties<'_>, fragment: &Path) -> bool {
    let at = |key| props.get(key).and_then(exit_micros);
    props.get("Result") == Some("success")
        && started_after(props, &[fragment]) == Some(true)
        && at("ExecMainStartTimestamp")
            .zip(at("ExecMainExitTimestamp"))
            .is_some_and(|(start, exit)| exit >= start)
}

struct Release<'a> {
    sources: BTreeMap<&'a str, Vec<u8>>,
    /// Units another unit starts only when it fails.
    handlers: BTreeSet<String>,
    shown: BTreeMap<String, String>,
}

impl Release<'_> {
    fn health(&self, entry: &UnitEntry, unit: &str) -> UnitHealth {
        let Some(props) = self.shown.get(unit).map(|text| Properties::parse(text)) else {
            return UnitHealth::default();
        };
        let fragment = props.get("FragmentPath").map(Path::new);
        let installed = fragment.and_then(|file| fs::read(file).ok());
        let current = installed
            .zip(self.sources.get(unit))
            .zip(props.get("NeedDaemonReload"))
            .map(|((installed, source), reload)| installed == *source && reload == "no");
        let run = match props.get("LoadState") {
            Some("loaded") => self.run(entry, unit, &props, fragment),
            Some("not-found") => Run::Missing,
            _ => Run::Unknown,
        };
        UnitHealth {
            failed: props.get("ActiveState") == Some("failed")
                || props
                    .get("Result")
                    .is_some_and(|result| result != "success"),
            current,
            run,
        }
    }

    fn run(
        &self,
        entry: &UnitEntry,
        unit: &str,
        props: &Properties<'_>,
        fragment: Option<&Path>,
    ) -> Run {
        let active = |props: &Properties<'_>| props.get("ActiveState") == Some("active");
        let timer = unit
            .strip_suffix(".service")
            .map(|stem| format!("{stem}.timer"))
            .filter(|timer| entry.files.contains(timer));
        if let Some(timer) = &timer {
            if !self
                .shown
                .get(timer)
                .is_some_and(|text| active(&Properties::parse(text)))
            {
                return Run::TimerInactive;
            }
        } else if self.handlers.contains(unit) {
            return Run::Proven;
        }
        if timer.is_some() || props.get("Type") == Some("oneshot") {
            return match fragment.is_some_and(|fragment| ran_well(props, fragment)) {
                true => Run::Proven,
                false => Run::Pending,
            };
        }
        if !active(props) {
            return Run::Inactive;
        }
        if !unit.ends_with(".service") {
            return Run::Proven;
        }
        // A service that runs on may still be the process from before the installation.
        match fragment
            .zip(program(props))
            .and_then(|(fragment, program)| started_after(props, &[fragment, program]))
        {
            Some(true) => Run::Proven,
            Some(false) => Run::OldProcess,
            None => Run::Unknown,
        }
    }
}

/// Observe the units of this host, giving each manager call a deadline.
pub(super) fn observe_host(repo: &Path, head: &str) -> BTreeMap<String, UnitHealth> {
    observe(repo, head, &|argv| manager(argv, MANAGER_DEADLINE))
}

/// Observe the manifest's systemd units against their definitions at `head`.
fn observe(repo: &Path, head: &str, systemctl: &Systemctl) -> BTreeMap<String, UnitHealth> {
    let blob = |path: &str| committed_blob(repo, head, path).ok().flatten();
    let Some(manifest) = blob(MANIFEST_PATH)
        .and_then(|bytes| Manifest::parse(std::str::from_utf8(&bytes).ok()?).ok())
    else {
        return BTreeMap::new();
    };
    // Templates have no unit of their own to ask; rendered units have no committed definition.
    let units: Vec<(&UnitEntry, &str)> = manifest
        .unit
        .iter()
        .filter(|entry| {
            entry.not_deployed.is_none()
                && entry.installer.is_none()
                && entry.source_dir() == "deploy/systemd"
        })
        .flat_map(|entry| entry.files.iter().map(move |file| (entry, file.as_str())))
        .filter(|(_, file)| !crate::deploy_manifest::is_template(file))
        .collect();
    let sources: BTreeMap<_, _> = units
        .iter()
        .filter_map(|(_, unit)| Some((*unit, blob(&format!("deploy/systemd/{unit}"))?)))
        .collect();
    let handlers = sources
        .values()
        .flat_map(|bytes| {
            String::from_utf8_lossy(bytes)
                .lines()
                .filter_map(|line| line.trim().strip_prefix("OnFailure="))
                .flat_map(|names| names.split_whitespace().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut shown = BTreeMap::new();
    for scope in [Scope::User, Scope::System] {
        let names: Vec<_> = units
            .iter()
            .filter(|(entry, _)| entry.scope == scope)
            .map(|(_, unit)| *unit)
            .collect();
        if !names.is_empty() {
            shown.extend(show(systemctl, scope, &names));
        }
    }
    let release = Release {
        sources,
        handlers,
        shown,
    };
    units
        .iter()
        .map(|(entry, unit)| ((*unit).to_owned(), release.health(entry, unit)))
        .collect()
}

#[cfg(test)]
#[path = "receipt_health_tests.rs"]
mod tests;
