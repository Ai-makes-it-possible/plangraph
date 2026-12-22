//! What is installed is what runs: after every timer run, restart the idle shipped services that
//! still execute a replaced file, and report the others until they no longer do.
use super::{binary_dir, restart_plan, rollout::restore::unit_dir, state_path, units::query};
use crate::deploy_manifest::{Manifest, Scope};
use crate::land::deploy_host::Sys;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) const SPAWND: &str = "pg-spawnd-serve.service";
/// Keeper has its own restart rule, so it is only reported here.
const KEEPER: &str = "plangraph-keeper.service";
const OVERDUE_SECS: u64 = 60 * 60;
const SIGHTINGS: &str = "installed-not-live.json";
const SETTLE_TRIES: u32 = 30;

/// Stop a hand-started unit so the installed definition of the same name can take over.
pub(super) fn replace_transient(sys: &dyn Sys, dir: &Path, unit: &str) -> io::Result<()> {
    let (_, shown) = query(sys, &["show", unit, "--property=Transient"])?;
    if !shown.lines().any(|line| line.trim() == "Transient=yes") {
        return Ok(());
    }
    // The transient definition may kill its whole control group; its runs must outlive it.
    let drop_in = dir.join(format!("{unit}.d"));
    let conf = drop_in.join("10-plangraph-handover.conf");
    fs::create_dir_all(&drop_in)?;
    fs::write(&conf, "[Service]\nKillMode=process\n")?;
    let step = |args: &[&str]| match query(sys, args)? {
        (true, _) => Ok(()),
        _ => Err(io::Error::other(format!(
            "systemctl --user {} failed",
            args.join(" ")
        ))),
    };
    let stopped = step(&["daemon-reload"]).and_then(|()| step(&["stop", unit]));
    // A collected transient unit is not loaded any more, which reset-failed reports as an error.
    let _ = query(sys, &["reset-failed", unit]);
    fs::remove_file(&conf)?;
    let _ = fs::remove_dir(&drop_in);
    stopped.and_then(|()| step(&["daemon-reload"]))
}

/// Restart idle services on replaced files and fail when one stayed stale past the limit.
/// A dry run only reports.
pub(super) fn sweep(repo: &Path, home: &Path, host: &str, dry_run: bool) -> Result<(), String> {
    let manifest = Manifest::load_from_repo(repo)?;
    let dir = unit_dir(home);
    if !has_shipped_unit_file(&manifest, &dir)? {
        return Ok(());
    }
    let mut not_live = BTreeMap::new();
    let mut restartable = Vec::new();
    let mut names = BTreeMap::new();
    let mut spawner = None;
    let mut errors = Vec::new();
    for unit in candidates(&manifest, &dir)? {
        let pid = main_pid(&unit)?;
        let Some((name, why)) = (pid != 0).then(|| replaced(pid, home, &manifest)).flatten() else {
            if unit == SPAWND {
                match settle(&unit, None, home, &manifest)? {
                    Ok(version) => spawner = version,
                    Err(why) => {
                        errors.push(format!("{unit}: {why}"));
                        not_live.insert(unit, why);
                    }
                }
            }
            continue;
        };
        if unit == KEEPER {
            not_live.insert(unit, format!("{why}; it restarts itself"));
            continue;
        }
        let work = work(pid);
        match &work {
            Some(work) if work.is_empty() && dry_run => println!("PLAN restart {unit}"),
            Some(work) if !work.is_empty() => println!("BUSY {unit}: {}", work.join(", ")),
            _ => {}
        }
        not_live.insert(unit.clone(), why);
        if manifest.binary.iter().any(|binary| binary.bin == name) {
            names.insert(unit.clone(), name);
        }
        restartable.push((unit, pid, work));
    }

    if !dry_run {
        for (unit, result) in restart_plan::apply_replaced(repo, restartable) {
            match result.as_str() {
                "restarted" => {
                    println!("RESTARTED {unit}");
                    let name = names.get(&unit).map(String::as_str);
                    match settle(&unit, name, home, &manifest)? {
                        Ok(version) => {
                            not_live.remove(&unit);
                            spawner = version.or(spawner);
                        }
                        Err(why) => {
                            errors.push(format!("{unit} after its restart: {why}"));
                            not_live.insert(unit, why);
                        }
                    }
                }
                "drained" | "hold_unknown_work" => {}
                failed => errors.push(format!("{unit}: {failed}")),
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
        Ok(())
    } else {
        Err(errors.join("; "))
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
    if dir.join(SPAWND).exists()
        && systemctl(&["is-enabled", SPAWND]).is_ok_and(|state| state.trim() == "enabled")
    {
        units.insert(SPAWND.into());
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

/// The name of the file a process executes and why that is not the installed one, if it is not.
fn replaced(pid: u32, home: &Path, manifest: &Manifest) -> Option<(String, String)> {
    let exe = PathBuf::from(format!("/proc/{pid}/exe"));
    let (link, running) = match fs::read_link(&exe).and_then(|link| Ok((link, fs::metadata(&exe)?)))
    {
        Ok(found) => found,
        Err(error) => {
            eprintln!("WARN host-sync cannot read the executable of process {pid}: {error}");
            return None;
        }
    };
    if let Some(path) = link
        .to_str()
        .and_then(|path| path.strip_suffix(" (deleted)"))
    {
        let name = file_name(Path::new(path));
        let why = format!("runs a deleted {name}");
        return Some((name, why));
    }
    let name = file_name(&link);
    if !manifest.binary.iter().any(|binary| binary.bin == name) {
        return None;
    }
    let installed = fs::metadata(binary_dir(home).join(&name)).ok()?;
    let why = format!("runs another {name} than the installed one");
    ((running.dev(), running.ino()) != (installed.dev(), installed.ino())).then_some((name, why))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_owned()
}

/// Live descendants in the service's own control group. Runs moved to their own scopes are not
/// the service's work: they survive its restart.
fn work(pid: u32) -> Option<Vec<String>> {
    let group = |pid: u32| fs::read_to_string(format!("/proc/{pid}/cgroup")).ok();
    let own = group(pid)?;
    let mut children: BTreeMap<u32, Vec<(u32, String)>> = BTreeMap::new();
    for entry in fs::read_dir("/proc").ok()?.filter_map(Result::ok) {
        let Some(child) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        // A process may exit while it is listed.
        let Ok(stat) = fs::read_to_string(format!("/proc/{child}/stat")) else {
            continue;
        };
        let Some((head, tail)) = stat.rsplit_once(')') else {
            continue;
        };
        let mut fields = tail.split_whitespace();
        let (Some(state), Some(parent)) = (fields.next(), fields.next()) else {
            continue;
        };
        if let (false, Ok(parent)) = (state == "Z", parent.parse()) {
            let command = head.split_once('(').map_or("", |(_, name)| name);
            children
                .entry(parent)
                .or_default()
                .push((child, command.to_owned()));
        }
    }
    let mut found = Vec::new();
    let mut parents = vec![pid];
    while let Some(parent) = parents.pop() {
        for (child, command) in children.remove(&parent).unwrap_or_default() {
            parents.push(child);
            if group(child).as_ref() == Some(&own) {
                found.push(format!("{command} pid {child}"));
            }
        }
    }
    Some(found)
}

struct Unready {
    why: String,
    /// No daemon answered, so a starting one may still do so.
    absent: bool,
}

/// Ask the running daemon whether it can launch and that it is the installed version.
fn ready(home: &Path) -> Result<String, Unready> {
    let fail = |why: String| Unready { why, absent: false };
    let bin = binary_dir(home).join("pg-spawnd");
    let run = |arg: &str| output(Command::new(&bin).arg(arg)).map_err(fail);
    let version = String::from_utf8_lossy(&run("--version")?.stdout)
        .trim()
        .to_owned();
    let reply = run("ready")?;
    if !reply.status.success() {
        return Err(Unready {
            why: format!(
                "not ready: {}",
                String::from_utf8_lossy(&reply.stderr).trim()
            ),
            absent: reply.status.code() == Some(2),
        });
    }
    let answer: serde_json::Value = serde_json::from_slice(&reply.stdout)
        .map_err(|error| fail(format!("unreadable ready reply: {error}")))?;
    if answer["status"] != "ready" || answer["version"] != version.as_str() {
        return Err(fail(format!(
            "ready answered {} {} instead of {version}",
            answer["status"], answer["version"]
        )));
    }
    Ok(version)
}

/// Wait for a restarted service to execute the installed file; the spawner also has to be ready.
/// `binary` is the installed program a restart has to bring up: until it does, the main process
/// may still be the manager's launcher.
fn settle(
    unit: &str,
    binary: Option<&str>,
    home: &Path,
    manifest: &Manifest,
) -> Result<Result<Option<String>, String>, String> {
    let mut why = "has no main process".to_owned();
    for attempt in 0..SETTLE_TRIES {
        if attempt > 0 {
            thread::sleep(Duration::from_secs(1));
        }
        let pid = main_pid(unit)?;
        if pid == 0 {
            continue;
        }
        let launching = binary.is_some_and(|binary| {
            fs::read_link(format!("/proc/{pid}/exe")).map_or(true, |exe| file_name(&exe) != binary)
        });
        if let Some((_, stale)) = replaced(pid, home, manifest) {
            why = stale;
        } else if launching {
            why = "has not started the installed program".to_owned();
        } else if unit != SPAWND {
            return Ok(Ok(None));
        } else {
            match ready(home) {
                Ok(version) => return Ok(Ok(Some(version))),
                Err(unready) if unready.absent => why = unready.why,
                Err(unready) => return Ok(Err(unready.why)),
            }
        }
    }
    Ok(Err(why))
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
