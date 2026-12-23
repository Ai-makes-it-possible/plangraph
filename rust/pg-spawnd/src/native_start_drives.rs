//! The work drive and build drive a native writer or batch takes when it starts: the chooser the
//! feeder asks, so the first drive of each list with room for one more start beside the writers
//! of this computer whose first check has not ended.
use crate::records::read_runs;
use pg_worker_core::{
    cargo_build_target::Placement,
    writer_start::{self, Drives, Unbuilt},
};
use serde_json::Value;
use std::{
    io,
    path::{Path, PathBuf},
};

/// The work directory and build placement of the run `record` under `state`, or the refusal.
/// `pin` is the build drive admission chose and `default` the directory of a host that lists no
/// work drive.
pub(super) fn start_drives(
    state: &Path,
    record: &Value,
    pin: Option<&Value>,
    default: PathBuf,
) -> Result<(PathBuf, Placement), String> {
    start_drives_with(state, record, pin, default, writer_start::take_drives)
}

/// [`start_drives`] with the reading of this computer's drives given by the caller.
fn start_drives_with(
    state: &Path,
    record: &Value,
    pin: Option<&Value>,
    default: PathBuf,
    take: impl FnOnce(&[Unbuilt], Option<&Placement>, &str) -> io::Result<Drives>,
) -> Result<(PathBuf, Placement), String> {
    let id = record["run_id"].as_str().ok_or("invalid run id")?;
    let pin = pin
        .map(|value| serde_json::from_value::<Placement>(value.clone()))
        .transpose()
        .map_err(|_| "disk_low: invalid admitted cargo target")?;
    let host = record["host"].as_str().unwrap_or("local");
    let drives = take(&unbuilt(state, id), pin.as_ref(), host).map_err(|e| e.to_string())?;
    let work = drives.work.map_or(default, |(root, _)| root.join(id));
    let build = drives.build.ok_or("disk_low: no build drive was chosen")?;
    Ok((work, build))
}

/// The builds still to come of the other writers that run on this computer.
fn unbuilt(state: &Path, own: &str) -> Vec<Unbuilt> {
    let here = |run: &&Value| {
        run["run_id"] != own && run["origin_receipt"] != true && run["overflow_remote"] != true
    };
    read_runs(state)
        .iter()
        .filter(here)
        .filter_map(|run| {
            writer_start::build_to_come(
                run["role"].as_str().unwrap_or_default(),
                run["status"].as_str().unwrap_or_default(),
                &run["first_check_ended"],
                &run["fast_checks"],
                &run["cwd"],
                &run["cargo_build"],
            )
        })
        .collect()
}

#[cfg(all(test, target_os = "linux"))]
#[path = "native_start_drives_tests.rs"]
mod tests;
