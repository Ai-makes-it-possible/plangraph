//! What is installed is what runs: after every timer run, restart the idle shipped services that
//! still execute a replaced file, and report the others until they no longer do.
use super::{binary_dir, restart_plan, rollout::restore::unit_dir, state_path};
use crate::deploy_manifest::{systemd::enabled, Manifest, Scope};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[path = "live_process.rs"]
mod process;
#[path = "live_spawnd.rs"]
pub(super) mod spawnd;
use process::{file_name, replaced, work};
use spawnd::SPAWND;

/// Keeper has its own restart rule, so it is only reported here.
const KEEPER: &str = "plangraph-keeper.service";
const OVERDUE_SECS: u64 = 60 * 60;
const SIGHTINGS: &str = "installed-not-live.json";
const SETTLE_TRIES: u32 = 30;

/// Restart idle services on replaced files. Fails on an unready spawner, on a service that cannot
/// be checked and on one stale past the limit. A dry run only reports. Returns false when this
/// host ships no service, so nothing was checked.
pub(super) fn sweep(repo: &Path, home: &Path, host: &str, dry_run: bool) -> Result<bool, String> {
    let manifest = Manifest::load_from_repo(repo)?;
    let dir = unit_dir(home);
    if !has_shipped_unit_file(&manifest, &dir)? {
        return Ok(false);
    }
    let mut not_live = BTreeMap::new();
    let mut spawner = None;
    let mut errors = Vec::new();
    if !dry_run {
        if let Err(error) = spawnd::resume(home, &dir, &manifest) {
            errors.push(format!("{SPAWND}: {error}"));
        }
    }
    for unit in candidates(&manifest, &dir)? {
        let pid = main_pid(&unit)?;
        let transient = unit == SPAWND && spawnd::transient_now()?;
        let stale = match (pid != 0)
            .then(|| replaced(pid, home, &manifest))
            .transpose()
        {
            Ok(stale) => stale.flatten(),
            Err(why) => {
                errors.push(format!("{unit}: {why}"));
                not_live.insert(unit, why);
                continue;
            }
        };
        let (name, why) = match stale {
            Some((name, why)) => (Some(name), why),
            None if transient => (None, "is the hand-started transient unit".to_owned()),
            None => {
                if unit == SPAWND {
                    match settle(&unit, None, home, &manifest)? {
                        Settled::Live(version) => spawner = version,
                        Settled::Unready(why) | Settled::Absent(why) => {
                            errors.push(format!("{unit}: {why}"));
                            not_live.insert(unit, why);
                        }
                    }
                }
                continue;
            }
        };
        if unit == KEEPER {
            not_live.insert(unit, format!("{why}; it restarts itself"));
            continue;
        }
        match restart(repo, home, &dir, &manifest, &unit, transient, dry_run) {
            Ok(true) => {
                println!("RESTARTED {unit}");
                let name =
                    name.filter(|name| manifest.binary.iter().any(|binary| binary.bin == *name));
                match settle(&unit, name.as_deref(), home, &manifest)? {
                    Settled::Live(version) => spawner = version.or(spawner),
                    Settled::Unready(why) | Settled::Absent(why) => {
                        errors.push(format!("{unit} after its restart: {why}"));
                        not_live.insert(unit, why);
                    }
                }
            }
            Ok(false) => {
                // Only the restart waits: an unready spawner fails this run.
                if unit == SPAWND {
                    if let Err(unready) = spawnd::ready(home) {
                        errors.push(format!("{unit}: {}", unready.why));
                    }
                }
                not_live.insert(unit, why);
            }
            Err(failed) => {
                errors.push(format!("{unit}: {failed}"));
                not_live.insert(unit, why);
            }
        }
    }

    if let Some(version) = spawner {
        println!("RELEASE UNIT {SPAWND} host={host} version={version}");
    }
    for (unit, why) in &not_live {
        println!("installed, not live: {unit} ({why})");
    }
    errors.extend(overdue(home, &not_live, dry_run)?);
    if errors.is_empty() {
        Ok(true)
    } else {
        Err(errors.join("; "))
    }
}

/// Restart one stale service if it is idle now. Its work is read here, directly before the stop,
/// because an earlier restart of this run can have given it some. Returns false when it waits.
fn restart(
    repo: &Path,
    home: &Path,
    dir: &Path,
    manifest: &Manifest,
    unit: &str,
    transient: bool,
    dry_run: bool,
) -> Result<bool, String> {
    let pid = main_pid(unit)?;
    let work = if pid == 0 && transient {
        Some(Vec::new())
    } else {
        work(pid)
    };
    match &work {
        Some(work) if !work.is_empty() => println!("BUSY {unit}: {}", work.join(", ")),
        Some(_) if dry_run => println!("PLAN restart {unit}"),
        _ => {}
    }
    if dry_run {
        return Ok(false);
    }
    if transient {
        let idle = work.is_some_and(|work| work.is_empty());
        return if idle {
            spawnd::hand_over(home, dir, manifest)
        } else {
            Ok(false)
        };
    }
    let mut results = restart_plan::apply_replaced(repo, vec![(unit.to_owned(), pid, work)]);
    match results.remove(unit).as_deref() {
        Some("restarted") => Ok(true),
        Some("drained" | "hold_unknown_work") | None => Ok(false),
        Some(failed) => Err(failed.to_owned()),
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

/// Running shipped services, plus an enabled spawner that should be running.
fn candidates(manifest: &Manifest, dir: &Path) -> Result<BTreeSet<String>, String> {
    let listed = systemctl(&[
        "list-units",
        "--type=service",
        "--state=running",
        "--plain",
        "--no-legend",
    ])?;
    let mut units: BTreeSet<String> = listed
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect();
    if dir.join(SPAWND).exists() {
        let reply = output(Command::new("systemctl").args(["--user", "is-enabled", SPAWND]))?;
        let state = String::from_utf8_lossy(&reply.stdout);
        // "transient": the installed unit sits beside a hand-started one of the same name.
        if enabled(state.trim()) || state.trim() == "transient" {
            units.insert(SPAWND.into());
        } else if state.trim().is_empty() {
            return Err(format!(
                "systemctl --user is-enabled {SPAWND} {}",
                reply.status
            ));
        }
    }
    units.retain(|unit| shipped(manifest, unit) && installed(dir, unit));
    Ok(units)
}

fn main_pid(unit: &str) -> Result<u32, String> {
    Ok(systemctl(&["show", unit, "--property=MainPID"])?
        .lines()
        .find_map(|line| line.strip_prefix("MainPID="))
        .and_then(|pid| pid.trim().parse().ok())
        .unwrap_or(0))
}

enum Settled {
    Live(Option<String>),
    /// A main process is there, but it is not current or not ready.
    Unready(String),
    /// No main process of the installed program, or no daemon that answers.
    Absent(String),
}

/// Wait for a restarted service to execute the installed file; the spawner also has to be ready.
/// `binary` is the installed program a restart has to bring up: until it does, the main process
/// may still be the manager's launcher.
fn settle(
    unit: &str,
    binary: Option<&str>,
    home: &Path,
    manifest: &Manifest,
) -> Result<Settled, String> {
    let mut last = Settled::Absent("has no main process".to_owned());
    for attempt in 0..SETTLE_TRIES {
        if attempt > 0 {
            thread::sleep(Duration::from_secs(1));
        }
        let pid = main_pid(unit)?;
        if pid == 0 {
            last = Settled::Absent("has no main process".to_owned());
            continue;
        }
        let launching = binary.is_some_and(|binary| {
            fs::read_link(format!("/proc/{pid}/exe")).map_or(true, |exe| file_name(&exe) != binary)
        });
        last = match replaced(pid, home, manifest) {
            Err(why) | Ok(Some((_, why))) => Settled::Unready(why),
            Ok(None) if launching => {
                Settled::Absent("has not started the installed program".to_owned())
            }
            Ok(None) if unit != SPAWND => return Ok(Settled::Live(None)),
            Ok(None) => match spawnd::ready(home) {
                Ok(version) => return Ok(Settled::Live(Some(version))),
                Err(unready) if unready.absent => Settled::Absent(unready.why),
                Err(unready) => return Ok(Settled::Unready(unready.why)),
            },
        };
    }
    Ok(last)
}

/// Persist first sightings so the limit holds across timer runs.
fn overdue(
    home: &Path,
    not_live: &BTreeMap<String, String>,
    dry_run: bool,
) -> Result<Vec<String>, String> {
    let path = state_path(home).join(SIGHTINGS);
    let mut seen: BTreeMap<String, u64> = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let had_sightings = !seen.is_empty();
    seen.retain(|unit, _| not_live.contains_key(unit));
    for unit in not_live.keys() {
        seen.entry(unit.clone()).or_insert(now);
    }
    if !dry_run && (had_sightings || !seen.is_empty()) {
        fs::create_dir_all(state_path(home)).map_err(|error| error.to_string())?;
        let bytes = serde_json::to_vec(&seen).map_err(|error| error.to_string())?;
        crate::atomic::write(&path, &bytes).map_err(|error| error.to_string())?;
    }
    Ok(seen
        .iter()
        .filter(|(_, first)| now.saturating_sub(**first) > OVERDUE_SECS)
        .map(|(unit, _)| format!("{unit} has run a replaced file for over 60 minutes"))
        .collect())
}

fn output(command: &mut Command) -> Result<Output, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    pg_worker_core::host_command::capture(command.stdin(Stdio::null()), Duration::from_secs(45))
        .map_err(|error| format!("{program}: {error}"))
}

fn systemctl(args: &[&str]) -> Result<String, String> {
    let reply = output(Command::new("systemctl").arg("--user").args(args))?;
    if !reply.status.success() {
        return Err(format!(
            "systemctl --user {} {}",
            args.join(" "),
            reply.status
        ));
    }
    Ok(String::from_utf8_lossy(&reply.stdout).into_owned())
}
