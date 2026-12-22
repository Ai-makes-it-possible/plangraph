//! Publish manifest unit definitions and apply their enablement under the release lock.
use super::rollout::restore::{unit_dir, Snapshot};
use super::unit_files::write_unit;
use super::unit_plan::{prepare_with_receipt, Plan, EXPLICIT_COPY};
use super::unit_preconditions::{hold_state, MASKED};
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
    let reload = plan.reload();
    let Plan {
        writes,
        mut records,
        activate: targets,
        disarm,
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
    if cfg!(target_os = "linux") && (reload || !records.is_empty()) {
        for unit in missing_failed(sys)? {
            systemctl(sys, &["reset-failed", &unit])?;
        }
    }

    for (unit, disarm) in disarm {
        if let Some(runtime) = disarm.remember {
            let path = hold_state(host.home, &unit);
            fs::create_dir_all(path.parent().expect("hold-state directory"))?;
            let mode = if runtime {
                "enabled-runtime"
            } else {
                "enabled"
            };
            crate::atomic::write(&path, mode.as_bytes())?;
        }
        systemctl(sys, &disarm.args(&unit))?;
    }
    for target in targets {
        let family = records.get_mut(&target.family).expect("manifest family");
        let name = &target.unit;
        let record =
            if let Some(runtime) = target.resume.filter(|_| target.companion_timer.is_none()) {
                resume_timer(host.home, sys, name, runtime, snapshot.as_deref_mut())?
            } else {
                activate(sys, name, false, snapshot.as_deref_mut())?
            };
        family
            .get_mut(name)
            .expect("activation target")
            .observe(record);
        if let Some(timer) = target.companion_timer {
            let record = if let Some(runtime) = target.resume {
                Some(resume_timer(
                    host.home,
                    sys,
                    &timer,
                    runtime,
                    snapshot.as_deref_mut(),
                )?)
            } else {
                companion_disposition(sys, &timer)?
            };
            if let Some(record) = record {
                family
                    .get_mut(&timer)
                    .expect("companion timer")
                    .observe(record);
            }
        }
    }
    Ok(records)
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
        .filter(|(_, record)| {
            record.explicit_copy_requested
                || (record.installed && record.skipped.as_deref() == Some(EXPLICIT_COPY))
        })
        .map(|(name, _)| name.clone())
        .collect();
    let Plan {
        writes,
        mut records,
        activate,
        disarm,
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
    if activate.iter().any(|target| target.resume.is_some()) {
        return Err(io::Error::other("released timer hold needs reconciliation"));
    }
    if cfg!(target_os = "linux") && !records.is_empty() {
        if let Some(unit) = missing_failed(&RealSys)?.first() {
            return Err(io::Error::other(format!(
                "{unit} has no unit file and is still failed"
            )));
        }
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
    for target in activate {
        let family = records.get_mut(&target.family).expect("manifest family");
        let record = disposition(&RealSys, &target.unit)?
            .ok_or_else(|| io::Error::other(format!("{} is not enabled", target.unit)))?;
        family
            .get_mut(&target.unit)
            .expect("activation target")
            .observe(record);
        if let Some(timer) = target.companion_timer {
            if let Some(record) = companion_disposition(&RealSys, &timer)? {
                family
                    .get_mut(&timer)
                    .expect("companion timer")
                    .observe(record);
            }
        }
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
            family[unit]["skipped"]
                .as_str()
                .is_some_and(super::unit_preconditions::withheld)
        })
    })
}

/// Return the observed enablement, or indicate that the unit needs enabling.
fn disposition(sys: &dyn Sys, unit: &str) -> io::Result<Option<UnitRecord>> {
    let (_, state) = query(sys, &["is-enabled", unit])?;
    let state = state.trim();
    let record = known_disposition(state);
    if record.is_none() && state != "disabled" {
        return Err(io::Error::other(format!(
            "{unit}: cannot determine enablement from {state:?}"
        )));
    }
    Ok(record)
}

/// Report a companion's observed enablement without requiring the release to enable it.
fn companion_disposition(sys: &dyn Sys, unit: &str) -> io::Result<Option<UnitRecord>> {
    disposition(sys, unit)
}

fn known_disposition(state: &str) -> Option<UnitRecord> {
    Some(match state {
        state if enabled(state) => UnitRecord {
            installed: true,
            enabled: true,
            skipped: None,
            explicit_copy_requested: false,
        },
        "masked" | "masked-runtime" => UnitRecord::installed("masked"),
        state @ ("static" | "alias" | "linked" | "linked-runtime" | "indirect" | "generated"
        | "transient") => UnitRecord::installed(state),
        _ => return None,
    })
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

/// Consume a released hold after restoring enablement or observing a change to a non-enableable unit.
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
    if record.skipped.as_deref() != Some(MASKED) {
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
        // Cleared while the file exists, so that a run after a failure here finds the unit again.
        if query(sys, &["is-failed", name])?.0 {
            systemctl(sys, &["reset-failed", name])?;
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

/// Plangraph units whose file is gone (retired or rolled back) that systemd still holds as failed.
/// An unreadable listing is an error: a release cannot then claim that none is left.
fn missing_failed(sys: &dyn Sys) -> io::Result<Vec<String>> {
    let args = ["list-units", "--failed", "--plain", "--no-legend"];
    let (success, listing) = query(sys, &args)?;
    if !success {
        return Err(io::Error::other(
            "systemctl --user list-units --failed failed",
        ));
    }
    Ok(listing
        .lines()
        .filter_map(|row| {
            let mut fields = row.split_whitespace();
            let (unit, load) = (fields.next()?, fields.next()?);
            let ours = unit.starts_with("pg-") || unit.starts_with("plangraph-");
            (ours && load == "not-found").then(|| unit.to_owned())
        })
        .collect())
}
