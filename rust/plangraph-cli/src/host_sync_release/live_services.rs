//! What is installed is what runs: after every timer run, restart the idle shipped services that
//! still execute a replaced file, and report the others until they no longer do.
use super::{binary_dir, restart_plan, rollout::restore::unit_dir};
use crate::deploy_manifest::{systemd::enabled, Manifest, Scope};
use crate::land::deploy_host::RealSys;
use crate::wait_pid::is_pid_alive;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    ops::ControlFlow,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Duration,
};

#[path = "live_limit.rs"]
mod limit;
#[path = "live_protected.rs"]
mod managed;
pub(super) use managed::pending;
use managed::{protected_stale, protected_units};
#[path = "live_systemd.rs"]
mod manager;
#[path = "live_process.rs"]
pub(in crate::host_sync::release) mod process;
#[path = "live_sightings.rs"]
mod sightings;
#[path = "live_spawnd.rs"]
pub(super) mod spawnd;
use manager::{main_pid, output, settle, systemctl, systemctl_within, Settled};
#[path = "live_verdict.rs"]
mod verdict;
use limit::{rest, wait, Limit, QUERY_LIMIT};
use process::{file_name, replaced, work};
use spawnd::SPAWND;

use crate::keeper_deploy::KEEPER;

/// These service processes participate in the close gate and the shorter incident deadline.
fn protected(unit: &str) -> bool {
    unit == KEEPER || (unit.starts_with("plangraph-state-shadow@") && unit.ends_with(".service"))
}

pub(super) struct SweepReport {
    pub checked: bool,
    pub error: Option<String>,
    pub incident: Option<String>,
}

/// List services on replaced files and, with `restarts`, restart the idle ones. Fails on an unready
/// spawner, on a service that cannot be checked and, with `restarts`, on one stale past the limit;
/// one service's error does not end the sweep. A dry run only reports. Returns false when this host
/// ships no service, so nothing was checked.
pub(super) fn sweep(
    repo: &Path,
    home: &Path,
    host: &str,
    dry_run: bool,
    restarts: bool,
    keeper_renewal: Option<&Path>,
    allow_renewal: bool,
) -> Result<SweepReport, String> {
    let manifest = Manifest::load_from_repo(repo)?;
    let dir = unit_dir(home);
    let resume_error = if dry_run {
        None
    } else {
        spawnd::resume(home, &dir, &manifest)
            .err()
            .map(|error| format!("{SPAWND}: {error}"))
    };
    if !has_shipped_unit_file(&manifest, &dir)? {
        return Ok(SweepReport {
            checked: resume_error.is_some(),
            error: resume_error.clone(),
            incident: resume_error,
        });
    }
    let mut found = Sweep {
        repo,
        home,
        dir,
        manifest,
        dry_run,
        restarts: restarts && allow_renewal,
        spawner_disabled: false,
        spawner: None,
        not_live: BTreeMap::new(),
        errors: resume_error.into_iter().collect(),
    };
    let managed::Protected {
        units: managed_units,
        mut seen,
    } = protected_units(&found.dir, home)?;
    let mut keeper_refusal = None;
    if shipped(&found.manifest, KEEPER) && installed(&found.dir, KEEPER) {
        if let Err(reason) = found.keeper(
            keeper_renewal,
            allow_renewal && !dry_run,
            seen.contains_key(KEEPER),
        ) {
            found.not_live.insert(KEEPER.into(), reason.clone());
            keeper_refusal = Some(reason);
            found.restarts = false;
        }
    }
    let (mut units, enabled) = candidates(&found.manifest, home, &found.dir)?;
    units.extend(
        managed_units
            .into_iter()
            .filter(|unit| shipped(&found.manifest, unit)),
    );
    units.remove(KEEPER);
    found.spawner_disabled = matches!(enabled, Some(Ok(false)));
    let unread = enabled.and_then(Result::err);
    for unit in &units {
        if protected(unit) && seen.contains_key(unit) && main_pid(unit) == Ok(0) {
            found
                .not_live
                .insert(unit.clone(), "has no main process".into());
            continue;
        }
        if let Err(error) = found.unit(unit, &mut seen) {
            if !protected(unit) {
                found.errors.push(format!("{unit}: {error}"));
            } else {
                keeper_refusal.get_or_insert_with(|| format!("{unit}: {error}"));
            }
            found.not_live.entry(unit.clone()).or_insert(error);
        }
    }
    // A spawner whose enablement is unknown was not read as healthy: its first sighting stays.
    let kept = unread.is_some().then_some(SPAWND);
    found.errors.extend(unread);

    if let Some(version) = found.spawner {
        println!("RELEASE UNIT {SPAWND} host={host} version={version}");
    }
    for (unit, why) in &found.not_live {
        println!("installed, not live: {unit} ({why})");
    }
    found.errors.extend(sightings::overdue(
        home,
        seen,
        &found.not_live,
        kept,
        dry_run,
        restarts,
    )?);
    let incident = (!found.errors.is_empty()).then(|| found.errors.join("; "));
    Ok(SweepReport {
        checked: true,
        error: keeper_refusal.or_else(|| incident.clone()),
        incident,
    })
}

/// One sweep over the services, and what it has learned so far.
struct Sweep<'a> {
    repo: &'a Path,
    home: &'a Path,
    dir: PathBuf,
    manifest: Manifest,
    dry_run: bool,
    restarts: bool,
    spawner_disabled: bool,
    spawner: Option<String>,
    not_live: BTreeMap<String, String>,
    errors: Vec<String>,
}

impl Sweep<'_> {
    /// Check one service and restart it when it is stale and idle.
    fn unit(&mut self, unit: &str, seen: &mut BTreeMap<String, u64>) -> Result<(), String> {
        let pid = main_pid(unit)?;
        // A disabled spawner is a candidate only while it runs.
        let asked = unit == SPAWND && verdict::held(self.restarts, self.spawner_disabled, true);
        let transient = unit == SPAWND && spawnd::transient_now()?;
        let stale = (pid != 0)
            .then(|| {
                if protected(unit) {
                    protected_stale(pid, self.home, &self.manifest)
                } else {
                    replaced(pid, self.home, &self.manifest)
                }
            })
            .transpose()?
            .flatten();
        let replaced = stale.as_ref().map(|(_, why)| why.clone());
        let (name, why) = match stale {
            Some((name, why)) => (Some(name), why),
            None if transient => (None, "is the hand-started transient unit".to_owned()),
            None if asked => return self.settle(unit, None, ""),
            None => return Ok(()),
        };
        self.not_live.insert(unit.into(), why);
        if self.restart(unit, transient, seen)? {
            println!("RESTARTED {unit}");
            self.not_live.remove(unit);
            let name = name.filter(|name| {
                let mut binaries = self.manifest.binary.iter();
                binaries.any(|binary| binary.bin == *name)
            });
            return self.settle(unit, name.as_deref(), " after its restart");
        }
        // Only the restart waits: an unready spawner fails this run.
        if asked {
            let end = Limit::new().end();
            verdict::ready(self.home, main_pid(unit)?, end, self.restarts)
                .map_err(|unready| unready.left(unit, replaced.as_deref(), self.restarts))?;
        }
        Ok(())
    }

    /// Record a service that is not serving from the installed file.
    fn settle(&mut self, unit: &str, binary: Option<&str>, when: &str) -> Result<(), String> {
        let (home, manifest) = (self.home, &self.manifest);
        match settle(
            unit,
            binary,
            home,
            manifest,
            self.restarts,
            &mut Limit::new(),
        ) {
            // A passing daemon of a replaced program releases nothing.
            Settled::Live(Some(answer)) if !answer.current => {
                let why = "runs another program than the installed pg-spawnd";
                self.not_live.insert(unit.into(), why.into());
            }
            Settled::Live(answer) => {
                self.spawner = answer.map(|answer| answer.version).or(self.spawner.take());
            }
            Settled::Unready(why) | Settled::Absent(why) => {
                if !protected(unit) {
                    self.errors.push(format!("{unit}{when}: {why}"));
                }
                self.not_live.insert(unit.into(), why);
            }
        }
        Ok(())
    }

    /// Restart one stale service if it is idle now. Its work is read here, directly before the
    /// stop, because an earlier restart of this run can have given it some. Returns false when it
    /// waits.
    fn restart(
        &self,
        unit: &str,
        transient: bool,
        seen: &mut BTreeMap<String, u64>,
    ) -> Result<bool, String> {
        if !self.restarts && !self.dry_run {
            return Ok(false);
        }
        let pid = main_pid(unit)?;
        let work = if pid == 0 && transient {
            Some(Vec::new())
        } else {
            work(pid)
        };
        match &work {
            Some(work) if !work.is_empty() => println!("BUSY {unit}: {}", work.join(", ")),
            Some(_) if self.dry_run => println!("PLAN restart {unit}"),
            _ => {}
        }
        if self.dry_run {
            return Ok(false);
        }
        if transient {
            let idle = work.is_some_and(|work| work.is_empty());
            return if idle {
                spawnd::hand_over(self.home, &self.dir, &self.manifest)
            } else {
                Ok(false)
            };
        }
        if protected(unit) && work.as_ref().is_some_and(Vec::is_empty) {
            sightings::record(self.home, seen, unit)?;
        }
        let services = vec![(unit.to_owned(), pid, work)];
        let mut results = restart_plan::apply_replaced(self.repo, services);
        match results.remove(unit).as_deref() {
            Some("restarted") => Ok(true),
            Some("drained" | "hold_unknown_work") | None => Ok(false),
            Some(failed) => Err(failed.to_owned()),
        }
    }
}

/// The manifest is the one list of services: a user unit it ships, directly or through a renderer.
fn shipped(manifest: &Manifest, unit: &str) -> bool {
    let user = |scope, skipped: &Option<String>| scope == Scope::User && skipped.is_none();
    matches!(manifest.unit_source(unit), Ok(Some((_, entry, _))) if user(entry.scope, &entry.not_deployed))
        || manifest.unit.iter().any(|entry| {
            user(entry.scope, &entry.not_deployed)
                && entry
                    .installer
                    .as_ref()
                    .is_some_and(|installer| installer.renders.iter().any(|name| name == unit))
        })
}

/// A template instance is installed when its template file is.
fn installed(dir: &Path, unit: &str) -> bool {
    let template = unit
        .split_once('@')
        .map(|(stem, _)| format!("{stem}@.service"));
    dir.join(unit).exists() || template.is_some_and(|name| dir.join(name).exists())
}

/// Keep hosts without installed services away from the user manager.
fn has_shipped_unit_file(manifest: &Manifest, dir: &Path) -> Result<bool, String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("{}: {error}", dir.display())),
    };
    Ok(entries.filter_map(Result::ok).any(|entry| {
        entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(".service") && shipped(manifest, name))
    }))
}

/// Whether the spawner is enabled, as far as its installed unit can be asked.
type Enablement = Option<Result<bool, String>>;

/// Running shipped services, plus an enabled spawner that should be running.
/// Also returns the spawner's enablement.
fn candidates(
    manifest: &Manifest,
    home: &Path,
    dir: &Path,
) -> Result<(BTreeSet<String>, Enablement), String> {
    let mut units = running_units()?;
    let enabled = dir.join(SPAWND).exists().then(|| spawner_enabled(home));
    if matches!(enabled, Some(Ok(true))) {
        units.insert(SPAWND.into());
    }
    units.retain(|unit| shipped(manifest, unit) && installed(dir, unit));
    Ok((units, enabled))
}

/// Read the running set in one systemd user manager request.
fn running_units() -> Result<BTreeSet<String>, String> {
    let listed = systemctl(&[
        "list-units",
        "--type=service",
        "--state=running",
        "--plain",
        "--no-legend",
    ])?;
    Ok(listed
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect())
}

fn spawner_enabled(home: &Path) -> Result<bool, String> {
    let mut command = Command::new("systemctl");
    command.args(["--user", "is-enabled", SPAWND]);
    let reply = output(&mut command, QUERY_LIMIT)?;
    let state = String::from_utf8_lossy(&reply.stdout);
    let state = state.trim();
    if state.is_empty() {
        return Err(format!(
            "systemctl --user is-enabled {SPAWND} {}",
            reply.status
        ));
    }
    // "transient" speaks of a hand-started unit of the same name, not of the installed one:
    // there only the installed unit's enablement link counts.
    let beside =
        || state == "transient" && spawnd::enabled_beside_transient(&RealSys, home, SPAWND);
    Ok(enabled(state) || beside())
}
