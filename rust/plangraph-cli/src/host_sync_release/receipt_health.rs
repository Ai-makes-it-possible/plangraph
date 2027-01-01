//! Read on its own host what each release unit says about itself.
use crate::deploy_manifest::stamp::{committed_blob_within, GIT_LIMIT};
use crate::deploy_manifest::systemd::{enabled, Properties};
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

const PROPERTIES: &str = "Id,LoadState,ActiveState,UnitFileState,Type,Result,NeedDaemonReload,FragmentPath,ExecStart,ExecMainStartTimestamp,ExecMainExitTimestamp,InvocationID,ConditionResult,DropInPaths";
/// A hung manager must not stall the rollout or the fleet read that asks it.
/// How long a one-shot run may take before its run in progress counts as not run.
const RUN_LIMIT_US: i64 = 15 * 60 * 1_000_000;
const MANAGER_DEADLINE: Duration = Duration::from_secs(3);

/// Separate facts from one read of a unit; none of them stands in for another. The record only
/// grows: earlier readers require `state` and `on`, and a reader takes every later field as optional.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct UnitHealth {
    /// One word for earlier readers, to whom only `ok` proves anything.
    state: String,
    /// Enabled or running, the unit or its family timer.
    on: bool,
    failed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    activation_failed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) activation_proven: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) process: Option<String>,
    /// Whether the loaded definition is the release's; `None` when either cannot be read.
    pub(crate) current: Option<bool>,
    pub(crate) run: Run,
}

impl UnitHealth {
    /// An earlier reader's record says it in its one word only.
    pub(crate) fn failed(&self) -> bool {
        self.failed || self.state == "failed"
    }

    /// Whether the owner switched the unit off by a condition drop-in, so no deploy check applies.
    pub(crate) fn off(&self) -> bool {
        self.current == Some(true) && self.run == Run::Off && !self.failed()
    }

    /// Whether the failed process belongs to the current installation.
    pub(crate) fn watch_failed(&self) -> bool {
        self.current == Some(true)
            && self.run != Run::OldProcess
            && self.failed()
            && self.activation_failed
    }
}

/// What the unit's process shows about the installed definition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Run {
    /// A plain service that is inactive because a drop-in condition is unmet: off by decision.
    Off,
    Proven,
    Inactive,
    TimerInactive,
    /// No good run since the installation yet.
    Pending,
    /// A run of the installed definition is in progress; it proves nothing and has not failed.
    Running,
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
    argv.extend(["show", "--timestamp=us+utc", "-p", PROPERTIES, "--"]);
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

/// When the file was written, in microseconds since the epoch.
fn written(file: &Path) -> Option<i64> {
    let modified = fs::metadata(file).and_then(|meta| meta.modified()).ok()?;
    i64::try_from(modified.duration_since(UNIX_EPOCH).ok()?.as_micros()).ok()
}

/// Use the Linux inode change time, which includes the rename into the installed path.
#[cfg(target_os = "linux")]
pub(super) fn published(file: &Path) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(file).ok()?;
    meta.ctime()
        .checked_mul(1_000_000)?
        .checked_add(meta.ctime_nsec() / 1000)
}

/// There is no systemd publication observation on this platform.
#[cfg(not(target_os = "linux"))]
pub(super) fn published(_: &Path) -> Option<i64> {
    None
}

/// Whether the main process started after every one of `files` was written.
fn started_after(props: &Properties<'_>, files: &[&Path]) -> Option<bool> {
    let start = props.get("ExecMainStartTimestamp").and_then(exit_micros)?;
    let mut last = 0;
    for file in files {
        last = last.max(written(file)?);
    }
    Some(start > 0 && start >= last)
}

/// The program of `ExecStart`, as the manager resolved it.
fn program<'a>(props: &Properties<'a>) -> Option<&'a Path> {
    let (_, rest) = props.get("ExecStart")?.split_once("path=")?;
    Some(Path::new(rest.split_once(" ;")?.0))
}

/// Whether the last run started after the installed definition was written and ended well.
/// While a run is in progress systemd has already reset `Result` to success and shows no exit
/// time, so nothing about the run before it can be read: a run in progress proves nothing.
fn ran_well(props: &Properties<'_>, fragment: &Path) -> bool {
    let at = |key| props.get(key).and_then(exit_micros);
    props.get("Result") == Some("success")
        && started_after(props, &[fragment]) == Some(true)
        && at("ExecMainStartTimestamp")
            .zip(at("ExecMainExitTimestamp"))
            .is_some_and(|(start, exit)| exit >= start)
}

/// Whether a run of the installed definition is in progress and still within its limit.
fn running(props: &Properties<'_>, fragment: &Path, now: i64) -> bool {
    let start = props.get("ExecMainStartTimestamp").and_then(exit_micros);
    props.get("ActiveState") == Some("activating")
        && props
            .get("ExecMainExitTimestamp")
            .and_then(exit_micros)
            .is_none()
        && started_after(props, &[fragment]) == Some(true)
        && start.is_some_and(|start| now.saturating_sub(start) <= RUN_LIMIT_US)
}

struct Release<'a> {
    sources: BTreeMap<&'a str, Vec<u8>>,
    /// Units another unit starts only when it fails.
    handlers: BTreeSet<String>,
    shown: BTreeMap<String, String>,
    published_us: Option<i64>,
    now: i64,
}

/// The timer of the same family that starts this service.
fn companion(entry: &UnitEntry, unit: &str) -> Option<String> {
    unit.strip_suffix(".service")
        .map(|stem| format!("{stem}.timer"))
        .filter(|timer| entry.files.contains(timer))
}

fn turned_on(props: &Properties<'_>) -> bool {
    matches!(
        props.get("ActiveState"),
        Some("active" | "activating" | "reloading")
    ) || props.get("UnitFileState").is_some_and(enabled)
}

fn released_state(failed: bool, current: Option<bool>, run: Run) -> &'static str {
    match (failed, run, current) {
        (true, ..) => "failed",
        (_, Run::Missing, _) => "missing",
        (_, _, None) | (_, Run::Unknown, _) => "unknown",
        (_, _, Some(false)) => "stale",
        (_, Run::Proven, _) => "ok",
        (_, Run::Off, _) => "off",
        (_, Run::Inactive, _) => "inactive",
        (_, Run::TimerInactive, _) => "timer_inactive",
        (_, Run::Running, _) => "running",
        (_, Run::Pending | Run::OldProcess, _) => "not_run",
    }
}

impl Release<'_> {
    /// Keep activation proof separate from the legacy loaded-definition and process gates.
    fn health(&self, entry: &UnitEntry, unit: &str) -> UnitHealth {
        let timer = companion(entry, unit);
        let on = [Some(unit), timer.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(|name| self.shown.get(name))
            .any(|text| turned_on(&Properties::parse(text)));
        let Some(props) = self.shown.get(unit).map(|text| Properties::parse(text)) else {
            return UnitHealth {
                state: released_state(false, None, Run::Unknown).into(),
                on,
                ..UnitHealth::default()
            };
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
        let failed = props.get("ActiveState") == Some("failed")
            || props
                .get("Result")
                .is_some_and(|result| result != "success");
        let loaded = props.get("LoadState") == Some("loaded") && current == Some(true);
        let service = unit.ends_with(".service");
        let start = props.get("ExecMainStartTimestamp").and_then(exit_micros);
        let fresh = loaded
            && start
                .zip(self.published_us)
                .is_some_and(|(start, published)| start > published)
            && fragment
                .zip(program(&props))
                .is_some_and(|(file, exe)| started_after(&props, &[file, exe]) == Some(true));
        let long_lived = service && timer.is_none() && props.get("Type") != Some("oneshot");
        let process = long_lived
            .then(|| {
                props
                    .get("InvocationID")
                    .and_then(super::rollout::invocation)
                    .zip(start)
                    .map(|(id, start)| format!("{id}:{start}"))
            })
            .flatten();
        UnitHealth {
            state: released_state(failed, current, run).into(),
            on,
            failed,
            current,
            run,
            activation_failed: failed && fresh,
            activation_proven: loaded
                && !failed
                && run == Run::Proven
                && (!service || (fresh && (!long_lived || process.is_some()))),
            process,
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
        let timer = companion(entry, unit);
        if let Some(timer) = &timer {
            let read = self.shown.get(timer).and_then(|text| {
                let props = Properties::parse(text);
                (props.get("LoadState") != Some("not-found")).then(|| props.get("ActiveState"))?
            });
            match read {
                Some("active") => {}
                Some(_) => return Run::TimerInactive,
                // A timer that was not read is not known to be off.
                None => return Run::Unknown,
            }
        } else if self.handlers.contains(unit) {
            return Run::Proven;
        }
        if timer.is_some() || props.get("Type") == Some("oneshot") {
            let Some(fragment) = fragment else {
                return Run::Pending;
            };
            // A run proves the release only if it began after the new programs were published.
            let after_publish = self.published_us.is_none_or(|published| {
                props
                    .get("ExecMainStartTimestamp")
                    .and_then(exit_micros)
                    .is_some_and(|start| start > published)
            });
            return if ran_well(props, fragment) && after_publish {
                Run::Proven
            } else if running(props, fragment, self.now) {
                Run::Running
            } else {
                Run::Pending
            };
        }
        if !active(props) {
            let held = props.get("ConditionResult") == Some("no")
                && props
                    .get("DropInPaths")
                    .is_some_and(|paths| !paths.is_empty());
            if held {
                return Run::Off;
            }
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

/// The current time in microseconds after the epoch.
fn now_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_micros()).ok())
        .unwrap_or(0)
}

/// Observe the units of this host, giving each manager call a deadline.
pub(super) fn observe_host(
    repo: &Path,
    head: &str,
    published_us: Option<i64>,
) -> BTreeMap<String, UnitHealth> {
    observe(repo, head, published_us, now_micros(), &|argv| {
        manager(argv, MANAGER_DEADLINE)
    })
}

/// Observe the manifest's systemd units against their definitions at `head`.
fn observe(
    repo: &Path,
    head: &str,
    published_us: Option<i64>,
    now: i64,
    systemctl: &Systemctl,
) -> BTreeMap<String, UnitHealth> {
    let blob = |path: &str| {
        committed_blob_within(repo, head, path, GIT_LIMIT)
            .ok()
            .flatten()
    };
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
        published_us,
        now,
    };
    units
        .iter()
        .map(|(entry, unit)| ((*unit).to_owned(), release.health(entry, unit)))
        .collect()
}

#[cfg(test)]
#[path = "receipt_health_tests.rs"]
mod tests;
