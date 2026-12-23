//! What is installed is what runs: after every timer run, restart the idle shipped services that
//! still execute a replaced file, and report the others until they no longer do.
use super::{binary_dir, restart_plan, rollout::restore::unit_dir};
use crate::deploy_manifest::{systemd::enabled, Manifest, Scope};
use crate::wait_pid::is_pid_alive;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    ops::ControlFlow,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

#[path = "live_process.rs"]
mod process;
#[path = "live_sightings.rs"]
mod sightings;
#[path = "live_spawnd.rs"]
pub(super) mod spawnd;
use process::{file_name, replaced, work};
use sightings::overdue;
use spawnd::SPAWND;

/// Keeper has its own restart rule, so it is only reported here.
const KEEPER: &str = "plangraph-keeper.service";
/// The one time limit of a wait for a service's state, and the most a single query may take.
const SETTLE_LIMIT: Duration = Duration::from_secs(120);
const QUERY_LIMIT: Duration = Duration::from_secs(45);
/// What each query of the reading made at the end of a wait may take.
const LAST_READING: Duration = Duration::from_secs(5);

/// Restart idle services on replaced files. Fails on an unready spawner, on a service that cannot
/// be checked and on one stale past the limit; one service's error does not end the sweep. A dry
/// run only reports. Returns false when this host ships no service, so nothing was checked.
pub(super) fn sweep(repo: &Path, home: &Path, host: &str, dry_run: bool) -> Result<bool, String> {
    let manifest = Manifest::load_from_repo(repo)?;
    let dir = unit_dir(home);
    if !has_shipped_unit_file(&manifest, &dir)? {
        return Ok(false);
    }
    let mut found = Sweep {
        repo,
        home,
        dir,
        manifest,
        dry_run,
        spawner: None,
        not_live: BTreeMap::new(),
        errors: Vec::new(),
    };
    if !dry_run {
        if let Err(error) = spawnd::resume(home, &found.dir, &found.manifest) {
            found.errors.push(format!("{SPAWND}: {error}"));
        }
    }
    let (units, unread) = candidates(&found.manifest, &found.dir)?;
    for unit in &units {
        if let Err(error) = found.unit(unit) {
            found.errors.push(format!("{unit}: {error}"));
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
    found
        .errors
        .extend(overdue(home, &found.not_live, kept, dry_run)?);
    if found.errors.is_empty() {
        Ok(true)
    } else {
        Err(found.errors.join("; "))
    }
}

/// One sweep over the services, and what it has learned so far.
struct Sweep<'a> {
    repo: &'a Path,
    home: &'a Path,
    dir: PathBuf,
    manifest: Manifest,
    dry_run: bool,
    spawner: Option<String>,
    not_live: BTreeMap<String, String>,
    errors: Vec<String>,
}

impl Sweep<'_> {
    /// Check one service and restart it when it is stale and idle.
    fn unit(&mut self, unit: &str) -> Result<(), String> {
        let pid = main_pid(unit)?;
        let transient = unit == SPAWND && spawnd::transient_now()?;
        let stale = (pid != 0)
            .then(|| replaced(pid, self.home, &self.manifest))
            .transpose()?
            .flatten();
        let (name, why) = match stale {
            Some((name, why)) => (Some(name), why),
            None if transient => (None, "is the hand-started transient unit".to_owned()),
            None if unit == SPAWND => return self.settle(unit, None, ""),
            None => return Ok(()),
        };
        if unit == KEEPER {
            self.not_live
                .insert(unit.into(), format!("{why}; it restarts itself"));
            return Ok(());
        }
        self.not_live.insert(unit.into(), why);
        if self.restart(unit, transient)? {
            println!("RESTARTED {unit}");
            self.not_live.remove(unit);
            let name = name.filter(|name| {
                let mut binaries = self.manifest.binary.iter();
                binaries.any(|binary| binary.bin == *name)
            });
            return self.settle(unit, name.as_deref(), " after its restart");
        }
        // Only the restart waits: an unready spawner fails this run.
        if unit == SPAWND {
            let deadline = Instant::now() + SETTLE_LIMIT;
            spawnd::ready(self.home, deadline).map_err(|unready| unready.why)?;
        }
        Ok(())
    }

    /// Record a service that is not serving from the installed file.
    fn settle(&mut self, unit: &str, binary: Option<&str>, when: &str) -> Result<(), String> {
        let deadline = Instant::now() + SETTLE_LIMIT;
        match settle(unit, binary, self.home, &self.manifest, deadline) {
            Settled::Live(version) => self.spawner = version.or(self.spawner.take()),
            Settled::Unready(why) | Settled::Absent(why) => {
                self.errors.push(format!("{unit}{when}: {why}"));
                self.not_live.insert(unit.into(), why);
            }
        }
        Ok(())
    }

    /// Restart one stale service if it is idle now. Its work is read here, directly before the
    /// stop, because an earlier restart of this run can have given it some. Returns false when it
    /// waits.
    fn restart(&self, unit: &str, transient: bool) -> Result<bool, String> {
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

/// Running shipped services, plus an enabled spawner that should be running.
/// Also returns why the spawner's enablement could not be read.
fn candidates(
    manifest: &Manifest,
    dir: &Path,
) -> Result<(BTreeSet<String>, Option<String>), String> {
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
    let mut unread = None;
    if dir.join(SPAWND).exists() {
        match spawner_enabled() {
            Ok(true) => {
                units.insert(SPAWND.into());
            }
            Ok(false) => {}
            Err(error) => unread = Some(error),
        }
    }
    units.retain(|unit| shipped(manifest, unit) && installed(dir, unit));
    Ok((units, unread))
}

fn spawner_enabled() -> Result<bool, String> {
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
    // "transient": the installed unit sits beside a hand-started one of the same name.
    Ok(enabled(state) || state == "transient")
}

fn main_pid(unit: &str) -> Result<u32, String> {
    main_pid_within(unit, QUERY_LIMIT)
}

fn main_pid_within(unit: &str, limit: Duration) -> Result<u32, String> {
    Ok(
        systemctl_within(&["show", unit, "--property=MainPID"], limit)?
            .lines()
            .find_map(|line| line.strip_prefix("MainPID="))
            .and_then(|pid| pid.trim().parse().ok())
            .unwrap_or(0),
    )
}

enum Settled {
    Live(Option<String>),
    /// A main process is there, but it is not current or not ready.
    Unready(String),
    /// No main process of the installed program, no daemon that answers, or an unknown state.
    Absent(String),
}

/// What a query of a wait may take: never past its end, except in the last reading made there.
fn rest(deadline: Instant) -> Duration {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        LAST_READING
    } else {
        left.min(QUERY_LIMIT)
    }
}

/// The one wait on a service: reads until an answer is final or `deadline` passes. It pauses for
/// at most a second, never past the end, and reads once more there before it answers.
fn wait<T>(deadline: Instant, mut read: impl FnMut() -> ControlFlow<T, T>) -> T {
    loop {
        let last = Instant::now() >= deadline;
        match read() {
            ControlFlow::Break(answer) => return answer,
            ControlFlow::Continue(answer) if last => return answer,
            ControlFlow::Continue(_) => {
                let left = deadline.saturating_duration_since(Instant::now());
                thread::sleep(left.min(Duration::from_secs(1)));
            }
        }
    }
}

/// Wait for a restarted service to execute the installed file; the spawner also has to be ready.
/// `binary` is the installed program a restart has to bring up: until it does, the main process
/// may still be the manager's launcher. No query of the wait runs past `deadline`.
fn settle(
    unit: &str,
    binary: Option<&str>,
    home: &Path,
    manifest: &Manifest,
    deadline: Instant,
) -> Settled {
    // A failed query leaves the state unknown: it is asked again while the limit lasts.
    wait(deadline, || {
        let absent = |why: String| ControlFlow::Continue(Settled::Absent(why));
        let pid = match main_pid_within(unit, rest(deadline)) {
            Ok(0) => return absent("has no main process".to_owned()),
            Ok(pid) => pid,
            Err(why) => return absent(why),
        };
        let launching = binary.is_some_and(|binary| {
            fs::read_link(format!("/proc/{pid}/exe")).map_or(true, |exe| file_name(&exe) != binary)
        });
        match replaced(pid, home, manifest) {
            // It ended between the two readings, so nothing of it runs.
            Err(why) if !is_pid_alive(pid, None).unwrap_or(true) => absent(why),
            Err(why) | Ok(Some((_, why))) => ControlFlow::Continue(Settled::Unready(why)),
            Ok(None) if launching => absent("has not started the installed program".to_owned()),
            Ok(None) if unit != SPAWND => ControlFlow::Break(Settled::Live(None)),
            Ok(None) => match spawnd::ready(home, deadline) {
                Ok(version) => ControlFlow::Break(Settled::Live(Some(version))),
                Err(unready) if unready.absent => absent(unready.why),
                Err(unready) => ControlFlow::Break(Settled::Unready(unready.why)),
            },
        }
    })
}

fn output(command: &mut Command, limit: Duration) -> Result<Output, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    pg_worker_core::host_command::capture(command.stdin(Stdio::null()), limit)
        .map_err(|error| format!("{program}: {error}"))
}

fn systemctl(args: &[&str]) -> Result<String, String> {
    systemctl_within(args, QUERY_LIMIT)
}

fn systemctl_within(args: &[&str], limit: Duration) -> Result<String, String> {
    let mut command = Command::new("systemctl");
    let reply = output(command.arg("--user").args(args), limit)?;
    if !reply.status.success() {
        return Err(format!(
            "systemctl --user {} {}",
            args.join(" "),
            reply.status
        ));
    }
    Ok(String::from_utf8_lossy(&reply.stdout).into_owned())
}
