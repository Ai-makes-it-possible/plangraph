//! The work drive and build drive a native writer or batch takes when it starts: the chooser the
//! feeder asks, so the first drive of each list with room for one more start beside the writers
//! of this computer whose first check has not ended.
use crate::records::unbuilt_writers;
use pg_worker_core::{
    cargo_build_target::Placement,
    work_copies,
    work_disks::{self, CheckoutKind},
    writer_start::{self, Drives, Unbuilt},
};
use serde_json::Value;
use std::{
    io,
    path::{Path, PathBuf},
};

/// Choose the build placement and prepare the checkout under the selected work root for `record`.
/// Use `default` on a host with no configured work drive, and recheck the admitted build `pin`.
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
    let others = unbuilt_writers(state, Some(record))?;
    let drives = take(&others, pin.as_ref(), host).map_err(|e| e.to_string())?;
    let build = drives.build.ok_or("disk_low: no build drive was chosen")?;
    let work = match drives.work {
        Some((root, _)) => {
            let repo = Path::new(record["repo"].as_str().ok_or("repo missing")?);
            let project = work_copies::project(repo).map_err(|error| error.to_string())?;
            let parent = work_disks::prepare_project_root(&root, &project, CheckoutKind::Runs)
                .map_err(|error| error.to_string())?;
            parent.join(id)
        }
        None => default,
    };
    Ok((work, build))
}

#[cfg(all(test, target_os = "linux"))]
#[path = "native_start_drives_tests.rs"]
mod tests;
