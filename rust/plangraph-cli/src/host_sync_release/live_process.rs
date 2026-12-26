//! What a service's main process executes, and whether the service has work in flight.
use super::binary_dir;
use crate::deploy_manifest::Manifest;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// The name of the file a process executes and why that is not the installed one, if it is not.
/// An executable that cannot be read is unknown, never current.
pub(super) fn replaced(
    pid: u32,
    home: &Path,
    manifest: &Manifest,
) -> Result<Option<(String, String)>, String> {
    let exe = PathBuf::from(format!("/proc/{pid}/exe"));
    let unknown =
        |error: io::Error| format!("cannot read the executable of process {pid}: {error}");
    let link = fs::read_link(&exe).map_err(unknown)?;
    let running = fs::metadata(&exe).map_err(unknown)?;
    if let Some(path) = link
        .to_str()
        .and_then(|path| path.strip_suffix(" (deleted)"))
    {
        let name = file_name(Path::new(path));
        let why = format!("runs a deleted {name}");
        return Ok(Some((name, why)));
    }
    let name = file_name(&link);
    if !manifest.binary.iter().any(|binary| binary.bin == name) {
        return Ok(None);
    }
    let installed = fs::metadata(binary_dir(home).join(&name))
        .map_err(|error| format!("cannot read the installed {name}: {error}"))?;
    let why = format!("runs another {name} than the installed one");
    let replaced = !same_file(&running, &installed);
    Ok(replaced.then_some((name, why)))
}

/// Whether two readings are of one file.
fn same_file(one: &fs::Metadata, other: &fs::Metadata) -> bool {
    (one.dev(), one.ino()) == (other.dev(), other.ino())
}

/// Whether process `pid` executes the very file at `file`. An unread process or file does not.
pub(super) fn executes(pid: u32, file: &Path) -> bool {
    matches!(execution_matches(pid, file), Ok(true))
}

/// Compare the actual running executable and the installed file by identity.
pub(in crate::host_sync::release) fn execution_matches(pid: u32, file: &Path) -> io::Result<bool> {
    let running = fs::metadata(format!("/proc/{pid}/exe"))?;
    Ok(same_file(&running, &fs::metadata(file)?))
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_owned()
}

/// Live descendants in the service's own control group. Runs moved to their own scopes are not
/// the service's work: they survive its restart.
pub(super) fn work(pid: u32) -> Option<Vec<String>> {
    work_in(pid, &|pid| {
        fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()
    })
}

fn work_in(pid: u32, group: &dyn Fn(u32) -> Option<String>) -> Option<Vec<String>> {
    let own = group(pid)?;
    let mut children: BTreeMap<u32, Vec<(u32, String)>> = BTreeMap::new();
    for entry in fs::read_dir("/proc").ok()?.filter_map(Result::ok) {
        let Some(child) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        // A process may exit while it is listed.
        let Ok(stat) = fs::read_to_string(format!("/proc/{child}/stat")) else {
            continue;
        };
        let Some((head, tail)) = stat.rsplit_once(')') else {
            continue;
        };
        let mut fields = tail.split_whitespace();
        let (Some(state), Some(parent)) = (fields.next(), fields.next()) else {
            continue;
        };
        if let (false, Ok(parent)) = (state == "Z", parent.parse()) {
            let command = head.split_once('(').map_or("", |(_, name)| name);
            children
                .entry(parent)
                .or_default()
                .push((child, command.to_owned()));
        }
    }
    let mut found = Vec::new();
    let mut parents = vec![pid];
    while let Some(parent) = parents.pop() {
        for (child, command) in children.remove(&parent).unwrap_or_default() {
            parents.push(child);
            if group(child).as_ref() == Some(&own) {
                found.push(format!("{command} pid {child}"));
            }
        }
    }
    Some(found)
}

/// A seat run is a descendant of the spawner in another control group.
#[test]
fn a_descendant_is_work_only_in_the_services_own_control_group() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let id = child.id();
    let listed = |groups_as: &str| {
        let group = |pid| Some(if pid == id { groups_as } else { "service" }.to_owned());
        let found = work_in(std::process::id(), &group).unwrap();
        found
            .iter()
            .any(|work| work.ends_with(&format!(" pid {id}")))
    };
    let (own, scoped) = (listed("service"), listed("seat.scope"));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(own);
    assert!(!scoped);
}
