//! The work drive and build drive a native writer or batch takes when it starts: the chooser the
//! feeder asks, so the first drive of each list with room for one more start beside the writers
//! of this computer whose first check has not ended.
use crate::records::unbuilt_writers;
use pg_spawnd::state::writer_admission_lock;
use pg_worker_core::{
    cargo_build_target::Placement,
    work_copies,
    work_disks::{self, CheckoutKind},
    writer_start::{self, Drives, Unbuilt},
};
use serde_json::{json, Value};
use std::{
    io,
    path::{Path, PathBuf},
};

/// Choose and publish the drives for `record` before another native start inventories them.
/// Use `default` on a host with no configured work drive, and recheck the admitted build `pin`.
/// Sample CPU here for fresh starts that have not already been sampled by registration.
pub(super) fn reserve_drives(
    state: &Path,
    path: &Path,
    record: &mut Value,
    pin: Option<&Value>,
    default: PathBuf,
    sample_cpu: bool,
) -> Result<(), String> {
    reserve_drives_with(
        state,
        path,
        record,
        pin,
        default.clone(),
        |others, pin, record| {
            let host = record["host"].as_str().unwrap_or("local");
            let drives = writer_start::take_drives(others, pin, host)?;
            crate::place::seat::recheck(record, others, &drives, &default)
                .map_err(io::Error::other)?;
            Ok(drives)
        },
        || {
            if sample_cpu {
                crate::native_writer_cpu::check().map_err(|error| error.to_string())?;
            }
            Ok(())
        },
    )
}

/// Hold the admission lock from the CPU sample through drive selection and durable reservation.
/// Propagate an interrupted reservation without recording disk pressure.
fn reserve_drives_with(
    state: &Path,
    path: &Path,
    record: &mut Value,
    pin: Option<&Value>,
    default: PathBuf,
    take: impl FnOnce(&[Unbuilt], Option<&Placement>, &mut Value) -> io::Result<Drives>,
    check_cpu: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let _admission = writer_admission_lock(state)
        .map_err(|error| format!("disk_low: writer admission lock: {error}"))?;
    check_cpu()?;
    let (cwd, placement) = start_drives_with(state, record, pin, default, take)?;
    record["cwd"] = json!(cwd);
    record["cargo_build"] = json!(placement);
    super::commands::mark_process(record);
    pg_worker_core::run::lifecycle::publish(state, path, record).map_err(|error| {
        if error.kind() == io::ErrorKind::Interrupted {
            error.to_string()
        } else {
            format!("disk_low: could not publish writer drive reservation: {error}")
        }
    })?;
    // A concurrent cancellation can replace the published reservation.
    if !pg_spawnd::record_file::read_json(path).is_ok_and(|saved| {
        saved["status"] == record["status"]
            && saved["cwd"] == record["cwd"]
            && saved["cargo_build"] == record["cargo_build"]
    }) {
        return Err("writer drive reservation is no longer active".into());
    }
    Ok(())
}

/// Resolve the drives for an inventory without publishing a reservation.
fn start_drives_with(
    state: &Path,
    record: &mut Value,
    pin: Option<&Value>,
    default: PathBuf,
    take: impl FnOnce(&[Unbuilt], Option<&Placement>, &mut Value) -> io::Result<Drives>,
) -> Result<(PathBuf, Placement), String> {
    let id = record["run_id"]
        .as_str()
        .ok_or("invalid run id")?
        .to_owned();
    let pin = pin
        .map(|value| serde_json::from_value::<Placement>(value.clone()))
        .transpose()
        .map_err(|_| "disk_low: invalid admitted cargo target")?;
    let others = unbuilt_writers(state, Some(record))?;
    let drives = take(&others, pin.as_ref(), record).map_err(|e| e.to_string())?;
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
