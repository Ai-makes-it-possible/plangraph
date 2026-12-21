//! Publish manifest unit definitions and apply their enablement under the release lock.
use super::rollout::restore::{unit_dir, Snapshot};
use super::unit_plan::{prepare_with_receipt, Plan, EXPLICIT_COPY};
use super::unit_preconditions::{hold_state, MASKED};
use super::{InstallHost, ReleaseStamp};
use crate::deploy_manifest::stamp::{UnitRecord, UnitRecords};
use crate::deploy_manifest::systemd::{enabled, held_inactive};
use crate::land::deploy_host::{RealSys, Sys};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Changes<'a> {
    pub(super) explicit: &'a [String],
    pub(super) snapshot: Option<&'a mut Snapshot>,
}

impl Changes<'_> {
    /// Save existing binaries when the caller owns a rollout journal.
    pub(super) fn capture_binaries(&mut self, bin: &Path, names: &[String]) -> io::Result<()> {
        if let Some(snapshot) = self.snapshot.as_deref_mut() {
            snapshot
                .capture_binaries(bin, names)
                .map_err(io::Error::other)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub(in crate::host_sync::release) struct UndoActivation {
    name: String,
    disable: bool,
    stop: bool,
}

/// Reconcile the committed release's unit files and activation state.
pub(super) fn install(
    plan: Plan,
    host: &InstallHost<'_>,
    mut snapshot: Option<&mut Snapshot>,
) -> io::Result<UnitRecords> {
    let reload = plan.reload();
    let Plan {
        writes,
        mut records,
        activate: targets,
        disarm,
        mut resume,
        retired,
    } = plan;
    let dir = unit_dir(host.home);
    let sys = host.systemd();
    remove_retired(sys, &retired)?;
    if !writes.is_empty() {
        if let Some(snapshot) = snapshot.as_deref_mut() {
            snapshot.capture_unit_files(&writes.keys().cloned().collect::<Vec<_>>())?;
        }
        fs::create_dir_all(&dir)?;
        for (path, bytes) in writes {
            write_unit(&path, &bytes)
                .map_err(|error| io::Error::other(format!("{}: {error}", path.display())))?;
        }
    }
    if reload {
        systemctl(sys, &["daemon-reload"])?;
    }

    for (unit, mode) in disarm {
        if let Some(runtime) = mode {
            let path = hold_state(host.home, &unit);
            fs::create_dir_all(path.parent().expect("hold-state directory"))?;
            let mode = if runtime {
                "enabled-runtime"
            } else {
                "enabled"
            };
            crate::atomic::write(&path, mode.as_bytes())?;
        }
        systemctl(sys, &["disable", "--now", &unit])?;
    }
    for (family, name) in targets {
        let record = if let Some(runtime) = resume.remove(&name) {
            resume_timer(host.home, sys, &name, runtime, snapshot.as_deref_mut())?
        } else {
            activate(sys, &name, false, snapshot.as_deref_mut())?
        };
        records
            .get_mut(&family)
            .expect("manifest family")
            .insert(name, record);
    }
    for (name, runtime) in resume {
        resume_timer(host.home, sys, &name, runtime, snapshot.as_deref_mut())?;
    }
    Ok(records)
}

/// Inspect a unit destination while accepting a checkout link as a replaceable entry.
pub(super) fn unit_destination(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() || metadata.is_symlink() => Ok(Some(metadata)),
        Ok(_) => Err(io::Error::other(
            "unit target must be a regular file or symlink",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Publish a unit without following its old symlink or taking permissions from its referent.
fn write_unit(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let permissions = unit_destination(path)?
        .filter(fs::Metadata::is_file)
        .map(|metadata| metadata.permissions());
    crate::atomic::stage_replacement(path, |file| {
        file.write_all(bytes)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        Ok(())
    })
}

/// Restore the link entry that was present before publishing a unit.
#[cfg(unix)]
pub(super) fn restore_unit_link(path: &Path, link: &Path) -> io::Result<()> {
    unit_destination(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    let stage = tempfile::tempdir_in(parent)?;
    let staged = stage.path().join("unit");
    std::os::unix::fs::symlink(link, &staged)?;
    fs::rename(staged, path)?;
    fs::File::open(parent)?.sync_all()
}

/// Check installed definitions and the reported disposition for the current roles and hold.
pub(super) fn verify(
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    installed: &UnitRecords,
    receipted: bool,
) -> io::Result<()> {
    let explicit: Vec<_> = installed
        .values()
        .flat_map(|family| family.iter())
        .filter(|(_, record)| record.installed && record.skipped.as_deref() == Some(EXPLICIT_COPY))
        .map(|(name, _)| name.clone())
        .collect();
    let Plan {
        writes,
        mut records,
        activate,
        disarm,
        resume,
        retired,
    } = prepare_with_receipt(
        repo,
        release,
        home,
        &explicit,
        &RealSys,
        receipted.then_some(installed),
    )?;
    if let Some(path) = retired.first() {
        return Err(io::Error::other(format!(
            "retired unit remains installed at {}",
            path.display()
        )));
    }
    if let Some(path) = writes.keys().next() {
        return Err(io::Error::other(format!(
            "{} differs from the release unit",
            path.display()
        )));
    }
    if !resume.is_empty() {
        return Err(io::Error::other("released timer hold needs reconciliation"));
    }
    for name in disarm.keys() {
        let (_, state) = query(&RealSys, &["is-enabled", name])?;
        let (_, activity) = query(&RealSys, &["is-active", name])?;
        if !held_inactive(Some(state.trim()), Some(activity.trim())) {
            return Err(io::Error::other(format!(
                "{name} is not confirmed disabled and inactive during owner_hold"
            )));
        }
    }
    for (family, name) in activate {
        let disposition = disposition(&RealSys, &name)?
            .ok_or_else(|| io::Error::other(format!("{name} is not enabled")))?;
        records
            .get_mut(&family)
            .expect("manifest family")
            .insert(name, disposition);
    }
    if *installed != records {
        return Err(io::Error::other(
            "release unit receipt differs from the host roles or holds",
        ));
    }
    Ok(())
}

/// Exclude intentionally withheld units from release-health attribution.
pub(super) fn withheld(receipt: &serde_json::Value, unit: &str) -> bool {
    receipt["units"].as_object().is_some_and(|families| {
        families.values().any(|family| {
            family[unit]["skipped"].as_str().is_some_and(|reason| {
                reason == crate::deploy_manifest::live::OWNER_HOLD
                    || reason == MASKED
                    || reason.starts_with(super::unit_preconditions::MISSING_INPUTS)
            })
        })
    })
}

/// Return the observed enablement, or indicate that the unit needs enabling.
fn disposition(sys: &dyn Sys, unit: &str) -> io::Result<Option<UnitRecord>> {
    let (_, state) = query(sys, &["is-enabled", unit])?;
    let disposition = match state.trim() {
        state if enabled(state) => UnitRecord {
            installed: true,
            enabled: true,
            skipped: None,
        },
        "disabled" => return Ok(None),
        "masked" | "masked-runtime" => UnitRecord::installed("masked"),
        state @ ("static" | "alias" | "linked" | "linked-runtime" | "indirect" | "generated"
        | "transient") => UnitRecord::installed(state),
        state => {
            return Err(io::Error::other(format!(
                "{unit}: cannot determine enablement from {state:?}"
            )))
        }
    };
    Ok(Some(disposition))
}

/// Enable and start the selected member while keeping existing enablement modes.
fn activate(
    sys: &dyn Sys,
    unit: &str,
    runtime: bool,
    snapshot: Option<&mut Snapshot>,
) -> io::Result<UnitRecord> {
    let before = match disposition(sys, unit)? {
        Some(record) if !record.enabled => return Ok(record),
        other => other,
    };
    let disable = before.is_none();
    let (active, _) = query(sys, &["is-active", unit])?;
    if let Some(snapshot) = snapshot.filter(|_| disable || !active) {
        snapshot.capture_activation(UndoActivation {
            name: unit.into(),
            disable,
            stop: !active,
        })?;
    }
    if disable {
        if runtime {
            systemctl(sys, &["enable", "--runtime", unit])?;
        } else {
            systemctl(sys, &["enable", unit])?;
        }
    }
    let record = if let Some(record) = before {
        record
    } else {
        disposition(sys, unit)?
            .ok_or_else(|| io::Error::other(format!("{unit} is still disabled after enable")))?
    };
    if record.enabled && !active {
        // Some units start a service that orders itself after the running host-sync job.
        systemctl(sys, &["start", "--no-block", unit])?;
    }
    Ok(record)
}

/// Consume a released hold after its former enablement has been restored.
fn resume_timer(
    home: &Path,
    sys: &dyn Sys,
    name: &str,
    runtime: bool,
    mut snapshot: Option<&mut Snapshot>,
) -> io::Result<UnitRecord> {
    let path = hold_state(home, name);
    if let Some(snapshot) = snapshot.as_deref_mut() {
        snapshot
            .capture_paths(std::slice::from_ref(&path))
            .map_err(io::Error::other)?;
    }
    let record = activate(sys, name, runtime, snapshot)?;
    if record.enabled {
        fs::remove_file(path)?;
    }
    Ok(record)
}

/// Undo new activation before restoring a failed rollout's unit definitions.
pub(in crate::host_sync::release) fn restore_activation(
    changes: &[UndoActivation],
) -> io::Result<()> {
    for change in changes.iter().rev() {
        let (_, state) = query(&RealSys, &["is-enabled", &change.name])?;
        // Stopping an enabled unit also cancels a queued start before it becomes active.
        if change.stop
            && (enabled(state.trim()) || query(&RealSys, &["is-active", &change.name])?.0)
        {
            systemctl(&RealSys, &["stop", "--no-block", &change.name])?;
        }
        if change.disable && state.trim() == "enabled" {
            systemctl(&RealSys, &["disable", &change.name])?;
        }
        if change.disable && state.trim() == "enabled-runtime" {
            systemctl(&RealSys, &["disable", "--runtime", &change.name])?;
        }
    }
    Ok(())
}

/// Apply a unit mutation and return a diagnostic naming the failed action.
fn systemctl(sys: &dyn Sys, args: &[&str]) -> io::Result<()> {
    let (success, _) = query(sys, args)?;
    if !success {
        return Err(io::Error::other(format!(
            "systemctl --user {} failed",
            args.join(" ")
        )));
    }
    Ok(())
}

/// Invoke the user systemd manager through the host runner.
pub(super) fn query(sys: &dyn Sys, args: &[&str]) -> io::Result<(bool, String)> {
    let mut argv = vec!["systemctl", "--user"];
    argv.extend(args);
    sys.run(&argv).map_err(io::Error::other)
}

/// Disarm and remove retired user definitions. Retirement survives a release rollback.
fn remove_retired(sys: &dyn Sys, paths: &[PathBuf]) -> io::Result<()> {
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| io::Error::other("invalid retired unit path"))?;
        if name.ends_with(".timer") {
            systemctl(sys, &["disable", "--now", name])?;
        } else if query(sys, &["is-active", name])?.0 {
            systemctl(sys, &["stop", name])?;
        }
    }
    for path in paths {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(io::Error::other(format!(
                    "remove retired unit {}: {error}",
                    path.display()
                )))
            }
        }
    }
    Ok(())
}
