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
    let running = fs::metadata(format!("/proc/{pid}/exe"));
    matches!((running, fs::metadata(file)), (Ok(one), Ok(other)) if same_file(&one, &other))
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

/// Whether a process start time (systemd `us+utc` form) is older than the last write of `file`.
/// A time or file that cannot be read predates nothing.
pub(super) fn predates(started: &str, file: &Path) -> bool {
    let written = fs::metadata(file)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|age| i64::try_from(age.as_micros()).ok());
    match (crate::land::deploy_run::exit_micros(started), written) {
        (Some(start), Some(written)) => start < written,
        _ => false,
    }
}

#[cfg(test)]
mod redefined_tests {
    use super::predates;
    use std::time::{Duration, UNIX_EPOCH};

    /// A service is stale when it started before its unit file was written, and only then.
    #[test]
    fn a_process_older_than_its_unit_file_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("job.service");
        let handle = std::fs::File::create(&file).unwrap();
        // 2026-01-01 00:00:10 UTC.
        handle
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_767_225_610))
            .unwrap();
        assert!(predates("Thu 2026-01-01 00:00:09.999999 UTC", &file));
        assert!(!predates("Thu 2026-01-01 00:00:10 UTC", &file));
        assert!(!predates("Thu 2026-01-01 00:00:11 UTC", &file));
        assert!(!predates("", &file));
        assert!(!predates(
            "Thu 2026-01-01 00:00:09 UTC",
            &dir.path().join("absent.service")
        ));
    }
}

/// The file that defines `unit`: its own, or the template of an instance.
pub(super) fn definition(dir: &Path, unit: &str) -> PathBuf {
    let own = dir.join(unit);
    match unit.split_once('@') {
        Some((stem, _)) if !own.exists() => dir.join(format!("{stem}@.service")),
        _ => own,
    }
}

/// Compiles of this user that use the cache server `server` but run outside its control group:
/// cargo, rustc and sccache client processes. Unknown when the process list cannot be read.
pub(super) fn cache_clients(server: u32) -> Option<Vec<String>> {
    use std::os::unix::fs::MetadataExt;
    let own = fs::metadata("/proc/self").ok()?.uid();
    let mut listed = Vec::new();
    for entry in fs::read_dir("/proc").ok()?.filter_map(Result::ok) {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let (Ok(meta), Ok(comm)) = (
            fs::metadata(format!("/proc/{pid}")),
            fs::read_to_string(format!("/proc/{pid}/comm")),
        ) else {
            continue;
        };
        listed.push((pid, meta.uid(), comm.trim().to_owned()));
    }
    Some(clients_in(server, own, &listed))
}

fn clients_in(server: u32, own: u32, listed: &[(u32, u32, String)]) -> Vec<String> {
    listed
        .iter()
        .filter(|(pid, uid, comm)| {
            *pid != server && *uid == own && matches!(comm.as_str(), "cargo" | "rustc" | "sccache")
        })
        .map(|(pid, _, comm)| format!("{comm} pid {pid}"))
        .collect()
}

/// Whether a daemon accepts connections on its socket.
pub(super) fn answers(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

/// The cache server's socket of this user, as its unit names it.
pub(super) fn cache_socket() -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let uid = fs::metadata("/proc/self").ok()?.uid();
            Some(PathBuf::from(format!("/run/user/{uid}")))
        })?;
    Some(runtime.join("plangraph-sccache/socket"))
}

/// Compiles of this user, and not the server itself, are the cache's work.
#[test]
fn only_other_compiles_of_this_user_are_cache_clients() {
    let listed = [
        (10, 1000, "sccache".to_owned()),
        (11, 1000, "sccache".to_owned()),
        (12, 1000, "rustc".to_owned()),
        (13, 1001, "cargo".to_owned()),
        (14, 1000, "bash".to_owned()),
    ];
    assert_eq!(
        clients_in(10, 1000, &listed),
        ["sccache pid 11", "rustc pid 12"]
    );
}
