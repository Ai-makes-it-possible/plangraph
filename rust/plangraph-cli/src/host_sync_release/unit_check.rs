//! Run a replaced scheduled oneshot once and put its old file back if it then fails.
use super::{unit_files::write_unit, units::query};
use crate::land::deploy_host::Sys;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The reason prefix of a unit whose new file failed its check.
pub(super) const FAILED: &str = "check_failed";
/// A start of the running sync would wait for itself.
const OWN_UNIT: &str = "plangraph-host-sync.service";
const WAIT: Duration = Duration::from_secs(120);

/// One unit that worked before this install, with the files to restore.
pub(super) struct Watched {
    name: String,
    before: Run,
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
}

struct Run {
    result: String,
    started: String,
    active: String,
}

fn run_of(sys: &dyn Sys, unit: &str) -> io::Result<Run> {
    let (_, text) = query(
        sys,
        &[
            "show",
            "--property=Result,ExecMainStartTimestampMonotonic,ActiveState",
            unit,
        ],
    )?;
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    Ok(Run {
        result: value("Result"),
        started: value("ExecMainStartTimestampMonotonic"),
        active: value("ActiveState"),
    })
}

/// Note the scheduled oneshots about to be replaced that succeeded on their last run.
pub(super) fn watch(
    sys: &dyn Sys,
    writes: &BTreeMap<PathBuf, Vec<u8>>,
    drop_ins: &BTreeMap<PathBuf, Vec<u8>>,
) -> io::Result<Vec<Watched>> {
    let mut watched = Vec::new();
    for (path, bytes) in writes {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let oneshot = String::from_utf8_lossy(bytes)
            .lines()
            .any(|line| line.trim() == "Type=oneshot");
        let timer = path.with_extension("timer");
        if !name.ends_with(".service") || name == OWN_UNIT || !oneshot || !timer.is_file() {
            continue;
        }
        if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
            continue;
        }
        // A held or stopped timer means the unit is not running here, so it is not started.
        let timer = timer.file_name().and_then(|name| name.to_str());
        if !query(sys, &["is-active", timer.unwrap_or_default()])?.0 {
            continue;
        }
        let before = run_of(sys, name)?;
        if before.result != "success" || matches!(before.started.as_str(), "" | "0") {
            continue;
        }
        let mut files = vec![(path.clone(), Some(fs::read(path)?))];
        let drop_in_dir = path.with_file_name(format!("{name}.d"));
        for drop_in in drop_ins.keys() {
            if drop_in.parent() == Some(&drop_in_dir) {
                files.push((drop_in.clone(), read(drop_in)?));
            }
        }
        watched.push(Watched {
            name: name.into(),
            before,
            files,
        });
    }
    Ok(watched)
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Start the unit once; `None` when it did not finish within the wait.
fn succeeds(sys: &dyn Sys, unit: &Watched) -> io::Result<Option<bool>> {
    if !query(sys, &["start", "--no-block", &unit.name])?.0 {
        return Ok(Some(false));
    }
    let deadline = Instant::now() + WAIT;
    loop {
        let now = run_of(sys, &unit.name)?;
        let running = matches!(
            now.active.as_str(),
            "activating" | "reloading" | "deactivating"
        );
        if !running && now.started != unit.before.started {
            return Ok(Some(now.result == "success" && now.active != "failed"));
        }
        if !running && now.active == "failed" {
            return Ok(Some(false));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Start each watched unit and restore the files of those that now fail.
pub(super) fn verify(sys: &dyn Sys, watched: Vec<Watched>) -> io::Result<Vec<String>> {
    let mut rolled_back = Vec::new();
    for unit in watched {
        match succeeds(sys, &unit)? {
            Some(true) => continue,
            None => {
                println!(
                    "NOT VERIFIED {}: still running after {} s",
                    unit.name,
                    WAIT.as_secs()
                );
                continue;
            }
            Some(false) => {}
        }
        for (path, bytes) in &unit.files {
            match bytes {
                Some(bytes) => write_unit(path, bytes)?,
                None => fs::remove_file(path)?,
            }
        }
        query(sys, &["daemon-reload"])?;
        query(sys, &["reset-failed", &unit.name])?;
        eprintln!(
            "ROLLED BACK {}: it ran before and failed with the release's file; its old file is back",
            unit.name
        );
        rolled_back.push(unit.name);
    }
    Ok(rolled_back)
}
