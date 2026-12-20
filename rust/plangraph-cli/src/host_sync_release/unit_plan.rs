//! Plan publication from one pinned manifest and the host's deployment roles.
use super::rollout::restore::unit_dir;
use super::ReleaseStamp;
use crate::deploy_manifest::stamp::{committed_blob, UnitRecord, UnitRecords};
use crate::deploy_manifest::{
    is_template, on_roles, report, retired_unit, scan, Manifest, Scope, UnitEntry, MANIFEST_PATH,
    RETIRED_UNIT_FILES,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const EXPLICIT_COPY: &str = "explicit_copy";

pub(super) struct Plan {
    pub(super) writes: BTreeMap<PathBuf, Vec<u8>>,
    pub(super) records: UnitRecords,
    pub(super) activate: Vec<(String, String)>,
    pub(super) retired: Vec<PathBuf>,
}

/// Report the pinned candidate's file changes and manager actions without applying them.
pub(super) fn preview(
    repo: &Path,
    head: &str,
    home: &Path,
    explicit: &[String],
) -> io::Result<Vec<String>> {
    let release = ReleaseStamp::from_revision(repo, head)?;
    let plan = prepare(repo, &release, home, explicit)?;
    let mut actions = Vec::new();
    for path in &plan.retired {
        actions.push(format!("disarm and remove retired {}", path.display()));
    }
    for path in plan.writes.keys() {
        actions.push(format!("copy committed unit to {}", path.display()));
    }
    if !plan.writes.is_empty() || !plan.activate.is_empty() || !plan.retired.is_empty() {
        actions.push("systemctl --user daemon-reload".into());
    }
    for (family, unit) in plan.activate {
        if crate::deploy_manifest::live::unit_owner_hold(&family, home) {
            actions.push(format!(
                "systemctl --user disable --now {unit} (owner_hold)"
            ));
        } else {
            actions.push(format!(
                "enable {unit} if disabled and start --no-block if inactive and enabled"
            ));
        }
    }
    Ok(actions)
}

/// Validate sources, destinations and the role map before publishing release files.
pub(super) fn prepare(
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    explicit: &[String],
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
    let dir = unit_dir(home);
    let mut plan = Plan {
        writes: BTreeMap::new(),
        records: UnitRecords::new(),
        activate: Vec::new(),
        retired: retired_files(&dir)?,
    };
    let mut destinations = BTreeSet::new();
    for entry in &manifest.unit {
        if retired_unit(&entry.name) || entry.files.iter().any(|name| retired_unit(name)) {
            return Err(io::Error::other(format!(
                "{} is a retired unit family",
                entry.name
            )));
        }
        let source_dir = entry.source_dir();
        let skip = skip_family(entry, &roles)?;
        let family = plan.records.entry(entry.name.clone()).or_default();
        for member in &entry.files {
            let named = source_dir == "deploy/systemd" && explicit.contains(member);
            let record = if let Some(reason) = skip.filter(|_| !named) {
                UnitRecord::skipped(reason)
            } else {
                if !destinations.insert(member.as_str()) {
                    return Err(io::Error::other(format!(
                        "duplicate unit destination {member}"
                    )));
                }
                queue_file(
                    repo,
                    release,
                    &format!("{source_dir}/{member}"),
                    dir.join(member),
                    &mut plan.writes,
                )?;
                UnitRecord::installed(if skip.is_some() {
                    EXPLICIT_COPY
                } else {
                    "family_member"
                })
            };
            family.insert(member.clone(), record);
        }
        if skip.is_none() {
            let target = entry.installed_enable_unit().map_err(io::Error::other)?;
            validate_name(target)?;
            if is_template(target) {
                family.insert(target.into(), UnitRecord::installed("instance_required"));
            } else {
                plan.activate.push((entry.name.clone(), target.to_owned()));
            }
        }
    }
    for name in explicit {
        if !retired_unit(name) && destinations.insert(name) {
            validate_name(name)?;
            queue_file(
                repo,
                release,
                &format!("deploy/systemd/{name}"),
                dir.join(name),
                &mut plan.writes,
            )?;
        }
    }
    Ok(plan)
}

/// Determine which manifest families the local installer may activate.
fn skip_family<'a>(entry: &'a UnitEntry, roles: &BTreeSet<String>) -> io::Result<Option<&'a str>> {
    if let Some(reason) = entry.not_deployed.as_deref() {
        return Ok(Some(reason));
    }
    if !cfg!(target_os = "linux") {
        return Ok(Some("systemd_unavailable"));
    }
    if entry.scope == Scope::System {
        return Ok(Some("operator_install"));
    }
    if entry.installer.is_some() {
        return Ok(Some("separate_installer"));
    }
    if on_roles(&entry.hosts, roles) {
        return Ok(None);
    }
    if roles.is_empty() {
        return Err(io::Error::other(format!("host roles are unknown for unit family {}. Set PG_HOST_ROLES, host-roles, or the local registry role", entry.name)));
    }
    Ok(Some("role_not_applicable"))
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
    let at_target = |error| io::Error::other(format!("{}: {error}", target.display()));
    crate::atomic::regular(&target).map_err(at_target)?;
    match fs::read(&target) {
        Ok(installed) if installed == bytes => return Ok(()),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(at_target(err)),
    }
    if writes.insert(target.clone(), bytes).is_some() {
        return Err(io::Error::other(format!(
            "duplicate unit destination {}",
            target.display()
        )));
    }
    Ok(())
}
