//! Read on its own host whether each release unit is current and healthy.
use crate::deploy_manifest::stamp::committed_blob;
use crate::deploy_manifest::systemd::{enabled, Properties};
use crate::deploy_manifest::{Manifest, Scope, UnitEntry, MANIFEST_PATH};
use crate::land::{deploy_host::Sys, deploy_run::exit_micros};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::UNIX_EPOCH,
};

const PROPERTIES: &str = "Id,LoadState,ActiveState,UnitFileState,Type,Result,NeedDaemonReload,FragmentPath,ExecMainStartTimestamp,ExecMainExitTimestamp";

/// `ok`, or why the unit proves nothing; `on` marks a unit that is enabled or running.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct UnitHealth {
    pub(crate) state: String,
    pub(crate) on: bool,
}

/// One `systemctl show` for every unit of a manager; a unit it does not answer for stays absent.
fn show(sys: &dyn Sys, scope: Scope, units: &[&str]) -> BTreeMap<String, String> {
    let mut argv = vec!["env", "TZ=UTC", "systemctl"];
    if scope == Scope::User {
        argv.push("--user");
    }
    argv.extend(["show", "-p", PROPERTIES, "--"]);
    argv.extend(units);
    let Ok((true, text)) = sys.run(&argv) else {
        return BTreeMap::new();
    };
    text.split("\n\n")
        .filter_map(|block| {
            let id = Properties::parse(block).get("Id")?.to_owned();
            Some((id, block.to_owned()))
        })
        .collect()
}

fn running(props: &Properties<'_>) -> bool {
    matches!(
        props.get("ActiveState"),
        Some("active" | "activating" | "reloading")
    )
}

fn turned_on(props: &Properties<'_>) -> bool {
    running(props) || props.get("UnitFileState").is_some_and(enabled)
}

/// Whether the last run started after the installed definition was written and succeeded.
fn ran_well(props: &Properties<'_>, fragment: &Path) -> bool {
    let at = |key| props.get(key).and_then(exit_micros);
    let installed = fs::metadata(fragment)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    // systemd prints whole seconds, so a run in the installation's own second does not count.
    props.get("Result") == Some("success")
        && installed
            .zip(at("ExecMainStartTimestamp"))
            .is_some_and(|(installed, start)| {
                start > 0
                    && start as u64 / 1_000_000 > installed.as_secs()
                    && at("ExecMainExitTimestamp").is_some_and(|exit| exit >= start)
            })
}

struct Release<'a> {
    sources: BTreeMap<&'a str, Vec<u8>>,
    /// Units another unit starts only when it fails.
    handlers: BTreeSet<String>,
    shown: BTreeMap<String, String>,
}

impl Release<'_> {
    fn state(&self, entry: &UnitEntry, unit: &str) -> &'static str {
        let Some(props) = self.shown.get(unit).map(|text| Properties::parse(text)) else {
            return "unknown";
        };
        match props.get("LoadState") {
            Some("loaded") => {}
            Some("not-found") => return "missing",
            _ => return "unknown",
        }
        let Some(fragment) = props.get("FragmentPath").map(Path::new) else {
            return "unknown";
        };
        if props.get("NeedDaemonReload") != Some("no")
            || fs::read(fragment).ok().as_ref() != self.sources.get(unit)
        {
            return "stale";
        }
        if props.get("ActiveState") == Some("failed") {
            return "failed";
        }
        let timer = companion(entry, unit);
        if let Some(timer) = &timer {
            if !self
                .shown
                .get(timer)
                .is_some_and(|text| Properties::parse(text).get("ActiveState") == Some("active"))
            {
                return "timer_inactive";
            }
        } else if self.handlers.contains(unit) {
            return "ok";
        }
        if timer.is_some() || props.get("Type") == Some("oneshot") {
            return if ran_well(&props, fragment) {
                "ok"
            } else if props
                .get("Result")
                .is_some_and(|result| result != "success")
            {
                "failed"
            } else {
                "not_run"
            };
        }
        if props.get("ActiveState") == Some("active") {
            "ok"
        } else {
            "inactive"
        }
    }

    fn on(&self, entry: &UnitEntry, unit: &str) -> bool {
        let on = |name: &str| {
            self.shown
                .get(name)
                .is_some_and(|text| turned_on(&Properties::parse(text)))
        };
        on(unit) || companion(entry, unit).is_some_and(|timer| on(&timer))
    }
}

/// The timer of the same family that starts this service.
fn companion(entry: &UnitEntry, unit: &str) -> Option<String> {
    unit.strip_suffix(".service")
        .map(|stem| format!("{stem}.timer"))
        .filter(|timer| entry.files.contains(timer))
}

/// Observe the manifest's systemd units against their definitions at `head`.
pub(super) fn observe(repo: &Path, head: &str, sys: &dyn Sys) -> BTreeMap<String, UnitHealth> {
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
            shown.extend(show(sys, scope, &names));
        }
    }
    let release = Release {
        sources,
        handlers,
        shown,
    };
    units
        .iter()
        .map(|(entry, unit)| {
            let health = UnitHealth {
                state: release.state(entry, unit).into(),
                on: release.on(entry, unit),
            };
            ((*unit).to_owned(), health)
        })
        .collect()
}

#[cfg(test)]
#[path = "receipt_health_tests.rs"]
mod tests;
