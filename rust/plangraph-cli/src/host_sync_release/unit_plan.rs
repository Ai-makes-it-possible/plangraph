//! Plan publication from one pinned manifest and the host's deployment roles.
use super::rollout::restore::unit_dir;
use super::{unit_preconditions, units::unit_destination, ReleaseStamp};
use crate::deploy_manifest::live::OWNER_HOLD;
use crate::deploy_manifest::stamp::{committed_blob, UnitRecord, UnitRecords};
use crate::deploy_manifest::unit_activation::Activation;
use crate::deploy_manifest::{
    report, retired_unit, scan, Manifest, MANIFEST_PATH, RETIRED_UNIT_FILES,
};
use crate::land::deploy_host::{RealSys, Sys};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const EXPLICIT_COPY: &str = "explicit_copy";
const EXPLICIT_COPIES: &str = "explicit:copies";

pub(super) struct Plan {
    pub(super) writes: BTreeMap<PathBuf, Vec<u8>>,
    pub(super) records: UnitRecords,
    pub(super) activate: Vec<(String, String)>,
    pub(super) disarm: BTreeMap<String, Option<bool>>,
    pub(super) resume: BTreeMap<String, bool>,
    pub(super) retired: Vec<PathBuf>,
}

impl Plan {
    /// Determine whether publication needs a systemd definition reload.
    pub(super) fn reload(&self) -> bool {
        !self.writes.is_empty()
            || !self.activate.is_empty()
            || !self.retired.is_empty()
            || !self.resume.is_empty()
    }
}

/// Report the pinned candidate's file changes and manager actions without applying them.
pub(super) fn preview(
    repo: &Path,
    head: &str,
    home: &Path,
    explicit: &[String],
) -> io::Result<Vec<String>> {
    let release = ReleaseStamp::from_revision(repo, head)?;
    let plan = prepare(repo, &release, home, explicit, &RealSys)?;
    let mut actions = Vec::new();
    for path in &plan.retired {
        actions.push(format!("disarm and remove retired {}", path.display()));
    }
    for path in plan.writes.keys() {
        actions.push(format!("copy committed unit to {}", path.display()));
    }
    if plan.reload() {
        actions.push("systemctl --user daemon-reload".into());
    }
    for unit in plan.disarm.keys() {
        actions.push(format!(
            "systemctl --user disable --now {unit} (owner_hold)"
        ));
    }
    for unit in plan.resume.keys() {
        actions.push(format!("restore host-sync timer enablement for {unit}"));
    }
    for (_, unit) in plan.activate {
        actions.push(format!(
            "enable {unit} if disabled and start --no-block if inactive and enabled"
        ));
    }
    for (family, records) in plan.records {
        if let Some(reason) = records.values().find_map(|row| {
            row.skipped.as_deref().filter(|reason| {
                *reason == crate::deploy_manifest::live::OWNER_HOLD
                    || reason.starts_with(unit_preconditions::MISSING_INPUTS)
            })
        }) {
            actions.push(format!("skip {family}: {reason}"));
        }
    }
    Ok(actions)
}

/// Refuse an invalid candidate before the rollout starts its mutation journal.
pub(super) fn preflight(
    repo: &Path,
    head: &str,
    home: &Path,
    explicit: &[String],
) -> io::Result<()> {
    let release = ReleaseStamp::from_revision(repo, head)?;
    prepare(repo, &release, home, explicit, &RealSys).map(|_| ())
}

/// Validate sources, destinations and the role map before publishing release files.
pub(super) fn prepare(
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    explicit: &[String],
    sys: &dyn Sys,
) -> io::Result<Plan> {
    prepare_with_receipt(repo, release, home, explicit, sys, None)
}

/// Build verification and installation plans from the same pinned unit policy.
pub(super) fn prepare_with_receipt(
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    explicit: &[String],
    sys: &dyn Sys,
    already_activated: Option<&UnitRecords>,
) -> io::Result<Plan> {
    let body = committed_blob(repo, &release.head, MANIFEST_PATH)?
        .ok_or_else(|| io::Error::other(format!("{MANIFEST_PATH} is missing from the release")))?;
    let manifest = Manifest::parse(std::str::from_utf8(&body).map_err(io::Error::other)?)
        .map_err(io::Error::other)?;
    // A binary-only release has no role selection. Registry projections still validate their input.
    let roles = if manifest.unit.is_empty() {
        BTreeSet::new()
    } else {
        crate::deploy_manifest::this_host_roles(&report::config(home)).map_err(io::Error::other)?
    };
    let applicable: BTreeSet<_> = manifest
        .units_for(&roles)
        .into_iter()
        .map(|entry| entry.name.as_str())
        .collect();
    let dir = unit_dir(home);
    let mut plan = Plan {
        writes: BTreeMap::new(),
        records: UnitRecords::new(),
        activate: Vec::new(),
        disarm: BTreeMap::new(),
        resume: BTreeMap::new(),
        retired: retired_files(&dir)?,
    };
    let mut destinations = BTreeSet::new();
    let mut managed = BTreeSet::new();
    let mut unknown_roles = Vec::new();
    for entry in &manifest.unit {
        if retired_unit(&entry.name) || entry.files.iter().any(|name| retired_unit(name)) {
            return Err(io::Error::other(format!(
                "{} is a retired unit family",
                entry.name
            )));
        }
        let source_dir = entry.source_dir();
        let activation = entry.activation();
        let skip = match activation {
            Activation::NotDeployed(reason) => Some(reason),
            _ if !cfg!(target_os = "linux") => Some("systemd_unavailable"),
            Activation::System => Some("operator_install"),
            Activation::Rendered(_) => Some("separate_installer"),
            Activation::NoEnableUnit => Some("no_unit_to_enable"),
            _ if applicable.contains(entry.name.as_str()) => None,
            _ if roles.is_empty() => {
                unknown_roles.push(format!("{}: host roles are unknown. Set PG_HOST_ROLES, host-roles, or the local registry role", entry.name));
                Some("unknown_roles")
            }
            _ => Some("role_not_applicable"),
        };
        let mut sources = BTreeMap::new();
        for member in &entry.files {
            let named = source_dir == "deploy/systemd" && explicit.contains(member);
            if skip.is_none() || named {
                sources.insert(
                    member.as_str(),
                    source_bytes(repo, release, &format!("{source_dir}/{member}"))?,
                );
            }
        }
        let mut withheld = None;
        if let Some(timer) = unit_preconditions::timer(entry)
            .filter(|_| cfg!(target_os = "linux") && skip.is_some() && !sources.is_empty())
        {
            validate_name(timer)?;
            let state = unit_preconditions::timer_state(&dir, sys, timer)?;
            if state.masked() {
                withheld = Some(unit_preconditions::MASKED.to_owned());
            }
        }
        if let (None, Activation::Direct(target)) = (skip, &activation) {
            validate_name(target)?;
            let marker = unit_preconditions::hold_marker(entry, home, target)?;
            let timer = unit_preconditions::timer(entry).or(marker.as_deref());
            let mut resume = None;
            if let Some(timer) = timer {
                validate_name(timer)?;
                let state = unit_preconditions::timer_state(&dir, sys, timer)?;
                let suspended = unit_preconditions::resume_mode(home, timer)?;
                if state.masked() {
                    withheld = Some(unit_preconditions::MASKED.to_owned());
                } else if marker.is_some() {
                    let remember = match state.enabled.as_str() {
                        "enabled-runtime" => Some(true),
                        "enabled" => Some(false),
                        _ if !state.present && timer.ends_with(".timer") => Some(false),
                        _ => None,
                    };
                    plan.disarm
                        .insert(timer.to_owned(), remember.filter(|_| suspended.is_none()));
                    withheld = Some(OWNER_HOLD.to_owned());
                } else if state.present && state.enabled == "disabled" && suspended.is_none() {
                    withheld = Some(OWNER_HOLD.to_owned());
                } else {
                    resume = suspended.map(|mode| (timer.to_owned(), mode));
                }
            }
            if withheld.is_none() {
                let activated = already_activated
                    .and_then(|families| families.get(&entry.name))
                    .and_then(|family| family.get(*target))
                    .is_some_and(|record| record.enabled);
                let missing = if activated {
                    Vec::new()
                } else {
                    unit_preconditions::missing(entry, home, &sources)
                };
                if !missing.is_empty() {
                    let mut reason = format!(
                        "{}: {}",
                        unit_preconditions::MISSING_INPUTS,
                        missing.join(", ")
                    );
                    if let Some(family) = &entry.env_family {
                        reason.push_str(&format!(" (host-sync --install-env {family})"));
                    }
                    withheld = Some(reason);
                } else {
                    plan.resume.extend(resume);
                }
            }
        }
        let family = plan.records.entry(entry.name.clone()).or_default();
        for member in &entry.files {
            managed.insert(member.as_str());
            let named = source_dir == "deploy/systemd" && explicit.contains(member);
            let record = if let Some(reason) = skip.filter(|_| !named) {
                UnitRecord::skipped(reason)
            } else if let Some(reason) = withheld
                .as_deref()
                .filter(|reason| *reason != crate::deploy_manifest::live::OWNER_HOLD)
            {
                UnitRecord::skipped(reason)
            } else {
                if !destinations.insert(member.as_str()) {
                    return Err(io::Error::other(format!(
                        "duplicate unit destination {member}"
                    )));
                }
                let bytes = sources
                    .remove(member.as_str())
                    .expect("selected unit source");
                queue_file(bytes, dir.join(member), &mut plan.writes)?;
                UnitRecord::installed(if skip.is_some() {
                    EXPLICIT_COPY
                } else {
                    withheld.as_deref().unwrap_or("family_member")
                })
            };
            family.insert(member.clone(), record);
        }
        match (skip, activation) {
            (None, Activation::Template(target)) => {
                validate_name(target)?;
                family.insert(target.into(), UnitRecord::installed("instance_required"));
            }
            (None, Activation::Direct(target)) if withheld.is_none() => {
                validate_name(target)?;
                plan.activate.push((entry.name.clone(), target.to_owned()));
            }
            _ => {}
        }
    }
    if !unknown_roles.is_empty() {
        return Err(io::Error::other(format!(
            "unit activation preflight refused: {}",
            unknown_roles.join("; ")
        )));
    }
    for name in explicit {
        if !retired_unit(name) && !managed.contains(name.as_str()) && destinations.insert(name) {
            validate_name(name)?;
            queue_file(
                source_bytes(repo, release, &format!("deploy/systemd/{name}"))?,
                dir.join(name),
                &mut plan.writes,
            )?;
            plan.records
                .entry(EXPLICIT_COPIES.into())
                .or_default()
                .insert(name.clone(), UnitRecord::installed(EXPLICIT_COPY));
        }
    }
    Ok(plan)
}

/// Refuse paths and option-shaped names in explicit copies and activation commands.
fn validate_name(name: &str) -> io::Result<()> {
    if name.starts_with('-') || name.contains(['/', '\\']) || !scan::is_unit_name(name) {
        return Err(io::Error::other(format!("invalid unit name {name:?}")));
    }
    Ok(())
}

/// Find the old local definitions, including symlinks left by an operator install.
fn retired_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if cfg!(target_os = "linux") {
        for name in RETIRED_UNIT_FILES {
            let path = dir.join(name);
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() || meta.is_symlink() => paths.push(path),
                Ok(_) => {
                    return Err(io::Error::other(format!(
                        "retired unit {} must be a file or symlink",
                        path.display()
                    )))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(io::Error::other(format!(
                        "inspect retired unit {}: {error}",
                        path.display()
                    )))
                }
            }
        }
    }
    Ok(paths)
}

/// Read the definition from the same committed release as its manifest row.
fn source_bytes(repo: &Path, release: &ReleaseStamp, source: &str) -> io::Result<Vec<u8>> {
    committed_blob(repo, &release.head, source)?
        .ok_or_else(|| io::Error::other(format!("{source} is missing from the release")))
}

/// Stage a replacement if the destination differs or is a symlink.
fn queue_file(
    bytes: Vec<u8>,
    target: PathBuf,
    writes: &mut BTreeMap<PathBuf, Vec<u8>>,
) -> io::Result<()> {
    let at_target = |error| io::Error::other(format!("{}: {error}", target.display()));
    if unit_destination(&target)
        .map_err(at_target)?
        .is_some_and(|metadata| metadata.is_file())
        && fs::read(&target).map_err(at_target)? == bytes
    {
        return Ok(());
    }
    if writes.insert(target.clone(), bytes).is_some() {
        return Err(io::Error::other(format!(
            "duplicate unit destination {}",
            target.display()
        )));
    }
    Ok(())
}
