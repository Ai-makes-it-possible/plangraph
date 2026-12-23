//! The spawner's unit: what its daemon answers, and the switch from a hand-started transient unit
//! of the same name to the installed one. Installation stops nothing: it enables the installed
//! unit beside the transient one, and the restart step switches once the daemon is idle.
use super::super::{
    binary_dir,
    rollout::restore::{unit_dir, Snapshot},
    state_path,
    units::{query, systemctl},
};
use super::{main_pid, output, rest, settle, systemctl_within, work, Settled, SETTLE_LIMIT};
use crate::deploy_manifest::Manifest;
use crate::land::deploy_host::{RealSys, Sys};
use pg_worker_core::readiness_receipt::{parse, Receipt};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

pub(in crate::host_sync::release) const SPAWND: &str = "pg-spawnd-serve.service";
const DROP_IN: &str = "10-plangraph-handover.conf";
const WAY_BACK: &str = "spawnd-handover.json";
const PREVIOUS: &str = "spawnd-previous";

/// The previous daemon's definition, on disk before the first change of a switch.
#[derive(Deserialize, Serialize)]
struct WayBack {
    files: Vec<(PathBuf, String)>,
}

pub(super) struct Unready {
    pub(super) why: String,
    /// No daemon answered, so a starting one may still do so.
    pub(super) absent: bool,
}

/// Ask the running daemon whether it can launch and that it is the installed version. Only a
/// complete receipt is an answer.
pub(super) fn ready(home: &Path, deadline: Instant) -> Result<String, Unready> {
    let unanswered = |why: String| Unready { why, absent: true };
    let answered = |why: String| Unready { why, absent: false };
    let bin = binary_dir(home).join("pg-spawnd");
    let run = |arg: &str| output(Command::new(&bin).arg(arg), rest(deadline)).map_err(unanswered);
    let version = String::from_utf8_lossy(&run("--version")?.stdout)
        .trim()
        .to_owned();
    let reply = run("ready")?;
    let said = String::from_utf8_lossy(&reply.stderr);
    match parse(&reply.stdout) {
        Some(Receipt::Ready { version: running }) if reply.status.success() => {
            if running == version {
                Ok(version)
            } else {
                Err(answered(format!(
                    "ready answered version {running} instead of {version}"
                )))
            }
        }
        Some(Receipt::Unready { .. }) => Err(answered(format!("not ready: {}", said.trim()))),
        _ => Err(unanswered(format!(
            "not ready: no readiness answer ({}) {}",
            reply.status,
            said.trim()
        ))),
    }
}

fn transient(sys: &dyn Sys) -> io::Result<bool> {
    let (_, shown) = query(sys, &["show", SPAWND, "--property=Transient"])?;
    Ok(shown.lines().any(|line| line.trim() == "Transient=yes"))
}

pub(super) fn transient_now() -> Result<bool, String> {
    transient(&RealSys).map_err(|error| error.to_string())
}

fn wants_link(dir: &Path) -> PathBuf {
    dir.join("default.target.wants").join(SPAWND)
}

/// Whether the installed unit is enabled while its name still means the transient one.
pub(in crate::host_sync::release) fn enabled_beside_transient(home: &Path, unit: &str) -> bool {
    unit == SPAWND && wants_link(&unit_dir(home)).is_symlink()
}

/// `enable` takes the file's path, because the name still means the transient unit.
pub(in crate::host_sync::release) fn enable_beside_transient(
    sys: &dyn Sys,
    dir: &Path,
    snapshot: Option<&mut Snapshot>,
) -> io::Result<()> {
    let link = wants_link(dir);
    if link.is_symlink() || !transient(sys)? {
        return Ok(());
    }
    if let Some(snapshot) = snapshot {
        snapshot.capture_paths(&[link]).map_err(io::Error::other)?;
    }
    systemctl(sys, &["enable", &dir.join(SPAWND).to_string_lossy()])
}

fn step(args: &[&str]) -> Result<(), String> {
    systemctl(&RealSys, args).map_err(|error| error.to_string())
}

fn drop_in(dir: &Path) -> PathBuf {
    dir.join(format!("{SPAWND}.d")).join(DROP_IN)
}

/// The transient definition may kill its whole control group; its runs must outlive a stop.
fn write_drop_in(dir: &Path) -> Result<(), String> {
    let conf = drop_in(dir);
    fs::create_dir_all(conf.parent().ok_or("unit folder")?)
        .and_then(|()| fs::write(&conf, "[Service]\nKillMode=process\n"))
        .map_err(|error| format!("{}: {error}", conf.display()))?;
    step(&["daemon-reload"])
}

fn remove_drop_in(dir: &Path) -> Result<(), String> {
    let path = drop_in(dir);
    match fs::remove_file(&path) {
        Ok(()) => {
            // Other drop-ins of the unit keep their folder.
            let _ = path.parent().map(fs::remove_dir);
            step(&["daemon-reload"])
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn save_way_back(home: &Path) -> Result<(), String> {
    let (_, shown) = query(
        &RealSys,
        &[
            "show",
            SPAWND,
            "--property=FragmentPath",
            "--property=DropInPaths",
        ],
    )
    .map_err(|error| error.to_string())?;
    let value = |name: &str| shown.lines().find_map(|line| line.strip_prefix(name));
    let fragment = value("FragmentPath=")
        .filter(|path| !path.is_empty())
        .ok_or("the transient unit names no definition to come back to")?;
    let mut files: Vec<(PathBuf, String)> = std::iter::once(fragment)
        .chain(value("DropInPaths=").unwrap_or_default().split_whitespace())
        .filter(|path| !path.ends_with(DROP_IN))
        .map(|path| {
            fs::read_to_string(path)
                .map(|body| (PathBuf::from(path), body))
                .map_err(|error| format!("{path}: {error}"))
        })
        .collect::<Result<_, String>>()?;
    fs::create_dir_all(state_path(home)).map_err(|error| error.to_string())?;
    let pid = main_pid(SPAWND)?;
    if pid != 0 {
        files[0].1 = keep_program(home, pid, &files[0].1)?;
    }
    let bytes = serde_json::to_vec(&WayBack { files }).map_err(|error| error.to_string())?;
    crate::atomic::write(&state_path(home).join(WAY_BACK), &bytes)
        .map_err(|error| error.to_string())
}

/// Copy the program the previous daemon runs, which an install has since replaced under its
/// name, and make `definition` start that copy with the same arguments.
fn keep_program(home: &Path, pid: u32, definition: &str) -> Result<String, String> {
    let copy = state_path(home).join(PREVIOUS);
    let failed = |error: io::Error| format!("keep the program of process {pid}: {error}");
    let mut running = fs::File::open(format!("/proc/{pid}/exe")).map_err(failed)?;
    crate::atomic::publish_executable_with(&copy, |file| io::copy(&mut running, file).map(drop))
        .map_err(failed)?;
    let command = fs::read_to_string(format!("/proc/{pid}/cmdline")).map_err(failed)?;
    // systemd reads `%` as a specifier; the `:` prefix keeps `$` literal.
    let quoted = |word: &str| {
        let word = word.replace('\\', "\\\\").replace('"', "\\\"");
        let word = word.replace('\n', "\\n");
        format!("\"{}\"", word.replace('%', "%%"))
    };
    let mut start = format!("ExecStart=:{}", quoted(&copy.to_string_lossy()));
    for argument in command.split_terminator('\0').skip(1) {
        start.push(' ');
        start.push_str(&quoted(argument));
    }
    let lines: Vec<&str> = definition
        .lines()
        .map(|line| match line.strip_prefix("ExecStart=") {
            Some(program) if !program.is_empty() => start.as_str(),
            _ => line,
        })
        .collect();
    if !lines.contains(&start.as_str()) {
        return Err("the transient definition names no program".into());
    }
    Ok(lines.join("\n") + "\n")
}

fn forget_way_back(home: &Path) -> Result<(), String> {
    fs::remove_file(state_path(home).join(WAY_BACK)).map_err(|error| error.to_string())
}

/// Bring the previous daemon back from its saved definition.
fn revive(home: &Path, dir: &Path) -> Result<(), String> {
    let path = state_path(home).join(WAY_BACK);
    let way_back: WayBack = fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    // The drop-in stays until the stop has succeeded: without it a stop may end the seats.
    write_drop_in(dir)?;
    step(&["stop", SPAWND])?;
    // Refused when no failed state is left.
    let _ = query(&RealSys, &["reset-failed", SPAWND]);
    remove_drop_in(dir)?;
    for (file, body) in &way_back.files {
        let parent = file.parent().ok_or("saved definition without a folder")?;
        fs::create_dir_all(parent)
            .and_then(|()| fs::write(file, body))
            .map_err(|error| format!("{}: {error}", file.display()))?;
    }
    step(&["daemon-reload"])?;
    step(&["start", SPAWND])?;
    forget_way_back(home)
}

/// Bring the previous daemon back and say why.
fn revived(home: &Path, dir: &Path, why: String) -> String {
    match revive(home, dir) {
        Ok(()) => {
            format!(
                "the installed unit did not take over and the previous daemon runs again: {why}"
            )
        }
        Err(error) => format!("{why}; the previous daemon is down: {error}"),
    }
}

/// The record goes once the installed daemon has answered ready. One that answers otherwise stays
/// in place, with the record; without an answer the previous daemon runs again.
fn judge(home: &Path, dir: &Path, manifest: &Manifest, deadline: Instant) -> Result<(), String> {
    match settle(SPAWND, Some("pg-spawnd"), home, manifest, deadline) {
        Settled::Live(_) => forget_way_back(home),
        Settled::Unready(_) => Ok(()),
        Settled::Absent(why) => Err(revived(home, dir, why)),
    }
}

/// Start the installed unit and judge what answers.
fn take_over(
    home: &Path,
    dir: &Path,
    manifest: &Manifest,
    deadline: Instant,
) -> Result<(), String> {
    match step(&["start", SPAWND]) {
        Ok(()) => judge(home, dir, manifest, deadline),
        Err(why) => Err(revived(home, dir, why)),
    }
}

/// Replace the transient unit by the installed one. Returns false when the daemon got work.
pub(super) fn hand_over(home: &Path, dir: &Path, manifest: &Manifest) -> Result<bool, String> {
    save_way_back(home)?;
    enable_beside_transient(&RealSys, dir, None).map_err(|error| error.to_string())?;
    write_drop_in(dir)?;
    let pid = main_pid(SPAWND)?;
    if pid != 0 && !work(pid).is_some_and(|work| work.is_empty()) {
        remove_drop_in(dir)?;
        forget_way_back(home)?;
        return Ok(false);
    }
    if let Err(why) = step(&["stop", SPAWND]) {
        revive(home, dir)?;
        return Err(why);
    }
    // A collected transient unit is not loaded any more, which reset-failed reports as an error.
    let _ = query(&RealSys, &["reset-failed", SPAWND]);
    remove_drop_in(dir)?;
    take_over(home, dir, manifest, Instant::now() + SETTLE_LIMIT)?;
    Ok(true)
}

/// What the manager says about the spawner's unit now.
struct UnitState {
    transient: bool,
    pid: u32,
    active: bool,
    queued: Option<Job>,
}

#[derive(Clone, Copy)]
enum Job {
    /// The unit is being ended, by a stop or anything else that is not a start.
    Stop,
    /// A start or a restart of it.
    Start,
}

/// Ask the manager for everything recovery decides on, within the wait's limit.
fn unit_state(deadline: Instant) -> Result<UnitState, String> {
    let shown = systemctl_within(
        &[
            "show",
            SPAWND,
            "--property=Transient",
            "--property=MainPID",
            "--property=ActiveState",
            "--property=Job",
        ],
        rest(deadline),
    )?;
    let value = |name: &str| {
        let line = shown.lines().find_map(|line| line.strip_prefix(name));
        line.unwrap_or_default().trim()
    };
    let id = value("Job=");
    let queued = if id.is_empty() {
        (value("ActiveState=") == "deactivating").then_some(Job::Stop)
    } else {
        let jobs = systemctl_within(
            &["list-jobs", "--plain", "--no-legend", SPAWND],
            rest(deadline),
        )?;
        let kind = jobs.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next() == Some(id)).then(|| fields.nth(1))?
        });
        match kind {
            Some("start" | "restart") => Some(Job::Start),
            Some(_) => Some(Job::Stop),
            // It ended since it was shown: the whole state is asked again.
            None => return Err(format!("{SPAWND}: job {id} is no longer listed")),
        }
    };
    Ok(UnitState {
        transient: value("Transient=") == "yes",
        pid: value("MainPID=").parse().unwrap_or(0),
        active: value("ActiveState=") == "active",
        queued,
    })
}

/// Finish a switch that an earlier run left open: cut short, or with a daemon not yet ready.
/// Nothing queued is cancelled while the one limit of the wait lasts.
pub(super) fn resume(home: &Path, dir: &Path, manifest: &Manifest) -> Result<(), String> {
    if !state_path(home).join(WAY_BACK).exists() {
        return Ok(());
    }
    let deadline = Instant::now() + SETTLE_LIMIT;
    let pause = Duration::from_secs(1);
    let (mut stopped, mut started) = (false, false);
    let state = loop {
        let state = unit_state(deadline);
        match state.as_ref().ok().map(|state| state.queued) {
            Some(None) => break state,
            Some(Some(Job::Stop)) => stopped = true,
            Some(Some(Job::Start)) => started = true,
            // Unknown: asked again while the limit lasts.
            None => {}
        }
        if rest(deadline) < pause * 2 {
            break state;
        }
        thread::sleep(pause);
    };
    match state {
        // A stop was under way: what it ended comes back.
        _ if stopped => revive(home, dir),
        // The previous daemon runs: never stopped, or brought back.
        Ok(state)
            if state.queued.is_none() && state.transient && state.active && state.pid != 0 =>
        {
            remove_drop_in(dir)?;
            forget_way_back(home)
        }
        // The stop had succeeded before this run.
        Ok(state) if state.queued.is_none() && !state.transient => {
            remove_drop_in(dir)?;
            if started {
                // Its start was under way: it stays only if it answers ready.
                match settle(SPAWND, Some("pg-spawnd"), home, manifest, deadline) {
                    Settled::Live(_) => forget_way_back(home),
                    Settled::Unready(why) | Settled::Absent(why) => Err(revived(home, dir, why)),
                }
            } else if state.pid == 0 {
                take_over(home, dir, manifest, deadline)
            } else {
                judge(home, dir, manifest, deadline)
            }
        }
        // Unknown or still queued when the limit ended, or the previous daemon is down.
        _ => revive(home, dir),
    }
}
