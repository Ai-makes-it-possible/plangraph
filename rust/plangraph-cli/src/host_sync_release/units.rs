//! Publish manifest unit definitions and apply their enablement under the release lock.
use super::rollout::restore::{unit_dir, Snapshot};
use super::{InstallHost, ReleaseStamp};
use crate::deploy_manifest::report;
use crate::deploy_manifest::stamp::{committed_blob, UnitRecord, UnitRecords};
use crate::deploy_manifest::{is_template, on_roles, Scope};
use crate::land::deploy_host::{RealSys, Sys};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Changes<'a> {
    pub(super) explicit: &'a [String],
    pub(super) snapshot: Option<&'a mut Snapshot>,
}

#[derive(Serialize, Deserialize)]
pub(in crate::host_sync::release) struct UndoActivation {
    name: String,
    disable: bool,
    stop: bool,
}

struct Plan {
    writes: BTreeMap<PathBuf, Vec<u8>>,
    records: UnitRecords,
    activate: Vec<(String, String)>,
}

/// Plan publication and activation from one pinned revision and the local role map.
fn plan(repo: &Path, release: &ReleaseStamp, home: &Path, explicit: &[String]) -> io::Result<Plan> {
    let manifest = report::manifest(repo, release).map_err(io::Error::other)?;
    let roles =
        crate::deploy_manifest::this_host_roles(&report::config(home)).map_err(io::Error::other)?;

    let dir = unit_dir(home);
    let mut writes = BTreeMap::new();
    let mut records = UnitRecords::new();
    let mut enable = Vec::new();
    let mut managed = BTreeSet::new();
    let mut destinations = BTreeSet::new();
    for entry in &manifest.unit {
        managed.extend(entry.files.iter().map(String::as_str));
        let skip = entry.not_deployed.as_deref().or_else(|| {
            if !on_roles(&entry.hosts, &roles) {
                Some("role_not_applicable")
            } else if !cfg!(target_os = "linux") {
                Some("systemd_unavailable")
            } else if entry.scope == Scope::System {
                Some("operator_install")
            } else if entry.installer.is_some() {
                Some("separate_installer")
            } else {
                None
            }
        });
        let family = records.entry(entry.name.clone()).or_default();
        for member in &entry.files {
            if let Some(reason) = skip {
                family.insert(member.clone(), UnitRecord::skipped(reason));
                continue;
            }
            if !destinations.insert(member) {
                return Err(io::Error::other(format!(
                    "duplicate unit destination {member}"
                )));
            }
            queue_file(
                repo,
                release,
                &format!("{}/{}", entry.source_dir(), member),
                dir.join(member),
                &mut writes,
            )?;
            family.insert(member.clone(), UnitRecord::installed("family_member"));
        }
        if skip.is_none() {
            let target = entry.installed_enable_unit().map_err(io::Error::other)?;
            if target.starts_with('-') || !crate::deploy_manifest::scan::is_unit_name(target) {
                return Err(io::Error::other(format!(
                    "invalid activation unit {target:?}"
                )));
            }
            if is_template(target) {
                family.insert(target.into(), UnitRecord::installed("instance_required"));
            } else {
                enable.push((entry.name.clone(), target.to_owned()));
            }
        }
    }
    for name in explicit {
        if !managed.contains(name.as_str()) && !crate::deploy_manifest::retired_unit(name) {
            queue_file(
                repo,
                release,
                &format!("deploy/systemd/{name}"),
                dir.join(name),
                &mut writes,
            )?;
        }
    }

    Ok(Plan {
        writes,
        records,
        activate: enable,
    })
}

/// Reconcile the committed release's unit files and activation state.
pub(super) fn install(
    repo: &Path,
    release: &ReleaseStamp,
    host: &InstallHost<'_>,
    mut changes: Changes<'_>,
) -> io::Result<UnitRecords> {
    let Plan {
        writes,
        mut records,
        activate: targets,
    } = plan(repo, release, host.home, changes.explicit)?;
    let dir = unit_dir(host.home);
    #[cfg(target_os = "linux")]
    let sys = host.sys;
    #[cfg(not(target_os = "linux"))]
    let sys = &RealSys;
    let reload = !writes.is_empty() || !targets.is_empty();
    if !writes.is_empty() {
        if let Some(snapshot) = changes.snapshot.as_deref_mut() {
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
            activate(sys, &name, changes.snapshot.as_deref_mut())?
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
    let Plan {
        writes,
        mut records,
        activate,
    } = plan(repo, release, home, &[])?;
    if let Some(path) = writes.keys().next() {
        return Err(io::Error::other(format!(
            "{} differs from the release unit",
            path.display()
        )));
    }
    for (family, name) in activate {
        let disposition = if crate::deploy_manifest::live::unit_owner_hold(&family, home) {
            let (enabled, _) = query(&RealSys, &["is-enabled", &name])?;
            let (active, _) = query(&RealSys, &["is-active", &name])?;
            if enabled || active {
                return Err(io::Error::other(format!(
                    "{name} is active or enabled during owner_hold"
                )));
            }
            UnitRecord::installed(crate::deploy_manifest::live::OWNER_HOLD)
        } else {
            let (enabled, value) = query(&RealSys, &["is-enabled", &name])?;
            if matches!(value.trim(), "masked" | "masked-runtime") {
                UnitRecord::installed("masked")
            } else if enabled && value.trim() == "enabled" {
                UnitRecord {
                    installed: true,
                    enabled: true,
                    skipped: None,
                }
            } else {
                return Err(io::Error::other(format!("{name} is not enabled")));
            }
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

/// Read a pinned source and stage a replacement only when the installed bytes differ.
fn queue_file(
    repo: &Path,
    release: &ReleaseStamp,
    source: &str,
    target: PathBuf,
    writes: &mut BTreeMap<PathBuf, Vec<u8>>,
) -> io::Result<()> {
    let bytes = committed_blob(repo, &release.head, source)?
        .ok_or_else(|| io::Error::other(format!("{source} is missing from the release")))?;
    crate::atomic::regular(&target)?;
    match fs::read(&target) {
        Ok(installed) if installed == bytes => return Ok(()),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    if writes.insert(target.clone(), bytes).is_some() {
        return Err(io::Error::other(format!(
            "duplicate unit destination {}",
            target.display()
        )));
    }
    Ok(())
}

/// Enable and start the selected member while keeping existing active instances running.
fn activate(sys: &dyn Sys, unit: &str, snapshot: Option<&mut Snapshot>) -> io::Result<UnitRecord> {
    let (_, enabled) = query(sys, &["is-enabled", unit])?;
    if matches!(enabled.trim(), "masked" | "masked-runtime") {
        return Ok(UnitRecord::installed("masked"));
    }
    let disable = enabled.trim() != "enabled";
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
    if !active {
        // Some units start a service that orders itself after the running host-sync job.
        systemctl(sys, &["start", "--no-block", unit])?;
    }
    Ok(UnitRecord {
        installed: true,
        enabled: true,
        skipped: None,
    })
}

/// Undo new activation before restoring a failed rollout's unit definitions.
pub(in crate::host_sync::release) fn restore_activation(
    changes: &[UndoActivation],
) -> io::Result<()> {
    for change in changes.iter().rev() {
        let (enabled, _) = query(&RealSys, &["is-enabled", &change.name])?;
        // Stopping an enabled unit also cancels a queued start before it becomes active.
        if change.stop && (enabled || query(&RealSys, &["is-active", &change.name])?.0) {
            systemctl(&RealSys, &["stop", "--no-block", &change.name])?;
        }
        if change.disable && enabled {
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
