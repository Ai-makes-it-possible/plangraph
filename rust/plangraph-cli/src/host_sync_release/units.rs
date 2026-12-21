//! Publish manifest unit definitions and apply their enablement under the release lock.
use super::rollout::restore::{unit_dir, Snapshot};
use super::unit_plan::{prepare, Plan, EXPLICIT_COPY};
use super::{InstallHost, ReleaseStamp};
use crate::deploy_manifest::stamp::{UnitRecord, UnitRecords};
use crate::deploy_manifest::systemd::{enabled, held_inactive};
use crate::land::deploy_host::{RealSys, Sys};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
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
    let Plan {
        writes,
        mut records,
        activate: targets,
        retired,
    } = plan;
    let dir = unit_dir(host.home);
    #[cfg(target_os = "linux")]
    let sys = host.sys;
    #[cfg(not(target_os = "linux"))]
    let sys = &RealSys;
    let reload = !writes.is_empty() || !targets.is_empty() || !retired.is_empty();
    remove_retired(sys, &retired)?;
    if !writes.is_empty() {
        if let Some(snapshot) = snapshot.as_deref_mut() {
            snapshot.capture_unit_files(&writes.keys().cloned().collect::<Vec<_>>())?;
        }
        fs::create_dir_all(&dir)?;
        for (path, bytes) in writes {
            crate::atomic::write_keeping_permissions(&path, &bytes)
                .map_err(|error| io::Error::other(format!("{}: {error}", path.display())))?;
        }
    }
    if reload {
        systemctl(sys, &["daemon-reload"])?;
    }

    for (family, name) in targets {
        let record = if crate::deploy_manifest::live::unit_owner_hold(&family, host.home) {
            systemctl(sys, &["disable", "--now", &name])?;
            UnitRecord::installed(crate::deploy_manifest::live::OWNER_HOLD)
        } else {
            activate(sys, &name, snapshot.as_deref_mut())?
        };
        records
            .get_mut(&family)
            .expect("manifest family")
            .insert(name, record);
    }
    Ok(records)
}

/// Check installed definitions and the reported disposition for the current roles and hold.
pub(super) fn verify(
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    installed: &UnitRecords,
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
        retired,
    } = prepare(repo, release, home, &explicit)?;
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
    for (family, name) in activate {
        let disposition = if crate::deploy_manifest::live::unit_owner_hold(&family, home) {
            let (_, state) = query(&RealSys, &["is-enabled", &name])?;
            let (_, activity) = query(&RealSys, &["is-active", &name])?;
            if !held_inactive(Some(state.trim()), Some(activity.trim())) {
                return Err(io::Error::other(format!(
                    "{name} is not confirmed disabled and inactive during owner_hold"
                )));
            }
            UnitRecord::installed(crate::deploy_manifest::live::OWNER_HOLD)
        } else {
            disposition(&RealSys, &name)?
                .ok_or_else(|| io::Error::other(format!("{name} is not enabled")))?
        };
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
fn activate(sys: &dyn Sys, unit: &str, snapshot: Option<&mut Snapshot>) -> io::Result<UnitRecord> {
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
        systemctl(sys, &["enable", unit])?;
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
fn query(sys: &dyn Sys, args: &[&str]) -> io::Result<(bool, String)> {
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
