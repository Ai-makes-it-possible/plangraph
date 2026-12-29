//! The work drive and build drive a native writer or batch takes when it starts: the chooser the
//! feeder asks, so the first drive of each list with room for one more start beside the writers
//! of this computer whose first check has not ended.
use crate::records::unbuilt_writers;
use pg_spawnd::state::writer_admission_lock;
use pg_worker_core::{
    admission::live,
    cargo_build_target::Placement,
    hosts::{HostRegistry, HostsError},
    work_copies,
    work_disks::{self, CheckoutKind},
    writer_start::{self, Drives, Receiver, Unbuilt},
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
        |others, pin, record| receive(record, others, pin, default.parent().unwrap_or(&default)),
        || {
            if sample_cpu {
                crate::native_writer_cpu::check().map_err(|error| error.to_string())?;
            }
            Ok(())
        },
    )
}

/// Bind placement to the registry identity and recheck the selected filesystems under the lock.
fn receive(
    record: &mut Value,
    others: &[Unbuilt],
    pin: Option<&Placement>,
    fallback: &Path,
) -> io::Result<Drives> {
    let host = record["host"].as_str().unwrap_or("local");
    let registry = match HostRegistry::load(
        &crate::worker_liveness::registry_path().map_err(io::Error::other)?,
    ) {
        Ok(registry) => registry,
        Err(HostsError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            return writer_start::take_drives(others, pin, host)
        }
        Err(error) => return Err(io::Error::other(error)),
    };
    let local = registry.self_host();
    if host != "local"
        && registry
            .resolve(host)
            .is_none_or(|entry| entry.id != local.id)
    {
        return Err(io::Error::other("writer reservation host mismatch"));
    }
    let (checkout, profile) = live::profile(local).map_err(io::Error::other)?;
    let env = |key: &str| std::env::var_os(key);
    let receiver = Receiver::new(&env, profile.as_ref())?;
    let proc = env("PLANGRAPH_PROC_ROOT").map_or_else(|| PathBuf::from("/proc"), PathBuf::from);
    let capacity = |reason| io::Error::other(live::Capacity::Host(reason));
    let probe = pg_worker_core::host_probe::probe_load_optional(&local.id, &proc)
        .map_err(|e| capacity(e.to_string()))?;
    let swap = live::swap_rate(&probe, &proc);
    let end = std::time::Instant::now() + writer_start::DISK_WINDOW;
    let drives = select_and_recheck(|exact| {
        receiver.choose(
            &local.id,
            others,
            pin,
            exact,
            &writer_start::system_probe(),
            (
                |path| work_disks::mounted_space_before(path, Some(end), None),
                |file| writer_start::backing_space(file, end),
            ),
        )
    })?;
    let resources = live::LiveResources::measure(local, &checkout, &proc, &drives, fallback)
        .map_err(capacity)?;
    let row = live::received(local, probe, swap, resources).map_err(io::Error::other)?;
    let receipt = live::admit_received(row).map_err(io::Error::other)?;
    if !record["placement"].is_object() {
        record["placement"] = json!({});
    }
    record["placement"]["target_resources"] = json!(receipt);
    receiver.commit_turns()?;
    Ok(drives)
}

/// Reread the actual chosen work and Cargo mounts before accepting the reservation.
fn select_and_recheck(
    choose: impl Fn(Option<&Drives>) -> io::Result<Drives>,
) -> io::Result<Drives> {
    let result = choose(None).and_then(|selected| choose(Some(&selected)));
    result.map_err(|error| {
        if work_disks::has_measured_shortage(&error) || error.kind() == io::ErrorKind::TimedOut {
            io::Error::other(live::Capacity::Disk(error))
        } else {
            error
        }
    })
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

#[cfg(all(test, target_os = "linux"))]
#[path = "native_receiver_tests.rs"]
mod receiver_tests;
