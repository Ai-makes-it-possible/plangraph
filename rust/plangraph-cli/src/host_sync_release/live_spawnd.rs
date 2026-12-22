//! The spawner's unit: what its daemon answers, and the switch from a hand-started transient unit
//! of the same name to the installed one. Installation stops nothing: it enables the installed
//! unit beside the transient one, and the restart step switches once the daemon is idle.
use super::super::{
    binary_dir,
    rollout::restore::{unit_dir, Snapshot},
    state_path,
    units::{query, systemctl},
};
use super::{main_pid, output, settle, work, Settled};
use crate::deploy_manifest::Manifest;
use crate::land::deploy_host::{RealSys, Sys};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

pub(in crate::host_sync::release) const SPAWND: &str = "pg-spawnd-serve.service";
const DROP_IN: &str = "10-plangraph-handover.conf";
const WAY_BACK: &str = "spawnd-handover.json";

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

/// Ask the running daemon whether it can launch and that it is the installed version.
pub(super) fn ready(home: &Path) -> Result<String, Unready> {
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
    let files = std::iter::once(fragment)
        .chain(value("DropInPaths=").unwrap_or_default().split_whitespace())
        .filter(|path| !path.ends_with(DROP_IN))
        .map(|path| {
            fs::read_to_string(path)
                .map(|body| (PathBuf::from(path), body))
                .map_err(|error| format!("{path}: {error}"))
        })
        .collect::<Result<_, _>>()?;
    let bytes = serde_json::to_vec(&WayBack { files }).map_err(|error| error.to_string())?;
    fs::create_dir_all(state_path(home)).map_err(|error| error.to_string())?;
    crate::atomic::write(&state_path(home).join(WAY_BACK), &bytes)
        .map_err(|error| error.to_string())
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
    remove_drop_in(dir)?;
    // Either may refuse when the installed unit never ran.
    let _ = query(&RealSys, &["stop", SPAWND]);
    let _ = query(&RealSys, &["reset-failed", SPAWND]);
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

/// Start the installed unit. If no daemon of it answers, the previous one runs again.
fn take_over(home: &Path, dir: &Path, manifest: &Manifest) -> Result<(), String> {
    let started = step(&["start", SPAWND]).and_then(|()| {
        match settle(SPAWND, Some("pg-spawnd"), home, manifest)? {
            Settled::Absent(why) => Err(why),
            Settled::Live(_) | Settled::Unready(_) => Ok(()),
        }
    });
    let Err(why) = started else {
        return forget_way_back(home);
    };
    revive(home, dir).map_err(|error| format!("{why}; the previous daemon is down: {error}"))?;
    Err(format!(
        "the installed unit did not take over and the previous daemon runs again: {why}"
    ))
}

/// Replace the transient unit by the installed one. Returns false when the daemon got work.
pub(super) fn hand_over(home: &Path, dir: &Path, manifest: &Manifest) -> Result<bool, String> {
    save_way_back(home)?;
    enable_beside_transient(&RealSys, dir, None).map_err(|error| error.to_string())?;
    // The transient definition may kill its whole control group; its runs must outlive it.
    let conf = drop_in(dir);
    fs::create_dir_all(conf.parent().ok_or("unit folder")?)
        .and_then(|()| fs::write(&conf, "[Service]\nKillMode=process\n"))
        .map_err(|error| format!("{}: {error}", conf.display()))?;
    step(&["daemon-reload"])?;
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
    take_over(home, dir, manifest)?;
    Ok(true)
}

/// Finish a switch that a killed run left unfinished.
pub(super) fn resume(home: &Path, dir: &Path, manifest: &Manifest) -> Result<(), String> {
    if !state_path(home).join(WAY_BACK).exists() {
        return Ok(());
    }
    remove_drop_in(dir)?;
    if main_pid(SPAWND)? == 0 {
        take_over(home, dir, manifest)
    } else {
        forget_way_back(home)
    }
}
