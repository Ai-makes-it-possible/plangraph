//! Classify unreadable Linux processes for each cleanup consumer.
use super::{invalid_inventory, observable_owner, paths, remaining, vanished, HygieneInventory};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Component, Path},
    time::Instant,
};

pub(crate) struct ProcStat {
    pub(crate) state: u8,
    pub(crate) parent: u32,
    pub(crate) started: u64,
}

pub(super) struct ProcessIdentity {
    pub(super) stat: ProcStat,
    pub(super) name: String,
}

pub(super) enum Unreadable {
    Foreign,
    SessionHelper,
    Scoped,
    Blocking,
}

/// Read the identity and parent of a live userspace task from its proc entry.
pub(crate) fn process_stat(pid: &Path) -> io::Result<Option<ProcStat>> {
    Ok(process_identity(pid)?.map(|task| task.stat))
}

/// Read the process name and parent from the same stat, including names with parentheses.
pub(super) fn process_identity(pid: &Path) -> io::Result<Option<ProcessIdentity>> {
    let stat = match fs::read(pid.join("stat")) {
        Ok(stat) => stat,
        Err(error) if vanished(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let end = stat
        .iter()
        .rposition(|&byte| byte == b')')
        .ok_or_else(invalid_inventory)?;
    let start = stat[..end]
        .iter()
        .position(|&byte| byte == b'(')
        .ok_or_else(invalid_inventory)?;
    let mut fields = std::str::from_utf8(&stat[end + 1..])
        .map_err(|_| invalid_inventory())?
        .split_ascii_whitespace();
    let state = fields
        .next()
        .filter(|field| field.len() == 1)
        .ok_or_else(invalid_inventory)?
        .as_bytes()[0];
    // An unreaped zombie has no cwd, descriptors or environment to protect.
    if matches!(state, b'Z' | b'X' | b'x') {
        return Ok(None);
    }
    let parent = fields
        .next()
        .and_then(|field| field.parse().ok())
        .ok_or_else(invalid_inventory)?;
    // Linux PF_KTHREAD from field 9 of /proc/PID/stat.
    let flags = fields
        .nth(4)
        .and_then(|field| field.parse::<u32>().ok())
        .ok_or_else(invalid_inventory)?;
    if flags & 0x0020_0000 != 0 {
        return Ok(None);
    }
    let started = fields
        .nth(12)
        .and_then(|field| field.parse().ok())
        .ok_or_else(invalid_inventory)?;
    Ok(Some(ProcessIdentity {
        stat: ProcStat {
            state,
            parent,
            started,
        },
        name: String::from_utf8_lossy(&stat[start + 1..end]).into_owned(),
    }))
}

/// Recognize the user manager by its proc name and its init parent.
fn user_manager(task: &ProcessIdentity) -> bool {
    task.name == "systemd" && task.stat.parent == 1
}

/// Match either process title used by the SSH server.
fn ssh_session(task: &ProcessIdentity) -> bool {
    matches!(task.name.as_str(), "sshd" | "sshd-session")
}

enum Ancestry {
    SessionHelper,
    Verified(BTreeSet<Vec<u8>>),
    Unavailable,
}

/// Recognize session ancestry and capture the nearest readable cwd below the manager.
fn ancestry(
    pid: &Path,
    task: &ProcessIdentity,
    uid: u32,
    deadline: Instant,
) -> io::Result<Ancestry> {
    if user_manager(task) {
        return Ok(Ancestry::SessionHelper);
    }
    let manager_child = matches!(task.name.as_str(), "(sd-pam)" | "gpg-agent" | "ssh-agent");
    let mount_helper = task.name == "fusermount3";
    let mut ssh_chain = ssh_session(task);
    let mut parent = task.stat.parent;
    let mut visited = BTreeSet::new();
    let mut cwd = BTreeSet::new();
    while parent != 1 {
        remaining(deadline)?;
        if parent == 0 || !visited.insert(parent) {
            return Ok(Ancestry::Unavailable);
        }
        let path = pid.with_file_name(parent.to_string());
        if path == pid {
            return Ok(Ancestry::Unavailable);
        }
        let Ok(Some(ancestor)) = process_identity(&path) else {
            return Ok(Ancestry::Unavailable);
        };
        if visited.len() == 1
            && (mount_helper
                || manager_child && user_manager(&ancestor) && observable_owner(&path) == Some(uid))
        {
            return Ok(Ancestry::SessionHelper);
        }
        if ssh_chain {
            if let Some(owner) = observable_owner(&path) {
                if owner != uid {
                    return Ok(Ancestry::SessionHelper);
                }
                ssh_chain = ssh_session(&ancestor);
            } else {
                ssh_chain = false;
            }
        }
        if user_manager(&ancestor) {
            break;
        }
        if cwd.is_empty() {
            let foreign = paths::foreign_mounts(&path).ok().flatten();
            let _ = paths::insert_link(&path.join("cwd"), &mut cwd, foreign.as_ref(), true);
        }
        parent = ancestor.stat.parent;
    }
    Ok(if ssh_chain || mount_helper {
        Ancestry::SessionHelper
    } else {
        Ancestry::Verified(cwd)
    })
}

/// Keep absolute arguments, including option values, in the same path set as open files.
fn command_paths(pid: &Path, deadline: Instant) -> io::Result<BTreeSet<Vec<u8>>> {
    let mut paths = BTreeSet::new();
    let Ok(command) = fs::read(pid.join("cmdline")) else {
        return Ok(paths);
    };
    for arg in command.split(|byte| *byte == 0) {
        remaining(deadline)?;
        let value = if !arg.starts_with(b"/") {
            arg.iter()
                .position(|&byte| byte == b'=')
                .map_or(arg, |eq| &arg[eq + 1..])
        } else {
            arg
        };
        let path = Path::new(OsStr::from_bytes(value));
        if !path.is_absolute() {
            continue;
        }
        if path
            .components()
            .any(|component| component == Component::ParentDir)
        {
            if let Ok(resolved) = path.canonicalize() {
                paths.insert(resolved.into_os_string().into_encoded_bytes());
            }
        } else {
            paths::retain_visible_name(&mut paths, path);
        }
    }
    Ok(paths)
}

/// A live own-UID gap must have a verified session role or usable path evidence.
/// Readable children already contribute their cwd and open paths through the same scan.
pub(super) fn classify_unreadable(
    pid: &Path,
    owner: Option<u32>,
    identity: Option<(&ProcessIdentity, &ProcessIdentity)>,
    deadline: Instant,
    row: &mut HygieneInventory,
) -> io::Result<Option<Unreadable>> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if owner.is_some_and(|owner| owner != uid) {
        return Ok(Some(Unreadable::Foreign));
    }
    let Some((start, task)) = identity.filter(|_| owner == Some(uid)) else {
        return Ok(Some(Unreadable::Blocking));
    };
    if start.stat.parent != task.stat.parent || start.name != task.name {
        return Ok(Some(Unreadable::Blocking));
    }
    let ancestry = ancestry(pid, task, uid, deadline)?;
    let mut args = match ancestry {
        Ancestry::SessionHelper => BTreeSet::new(),
        _ => command_paths(pid, deadline)?,
    };
    let current = match process_identity(pid) {
        Ok(None) => return Ok(None),
        Ok(Some(current)) if current.stat.started != task.stat.started => return Ok(None),
        Ok(Some(current)) => current,
        Err(_) => return Ok(Some(Unreadable::Blocking)),
    };
    if current.stat.parent != task.stat.parent || current.name != task.name {
        return Ok(Some(Unreadable::Blocking));
    }
    let has_command_path = !args.is_empty();
    row.open_paths.append(&mut args);
    Ok(Some(match ancestry {
        Ancestry::SessionHelper => {
            *row = HygieneInventory::default();
            Unreadable::SessionHelper
        }
        Ancestry::Verified(mut cwd) if !cwd.is_empty() || has_command_path => {
            row.cwds.append(&mut cwd);
            Unreadable::Scoped
        }
        Ancestry::Verified(_) | Ancestry::Unavailable => Unreadable::Blocking,
    }))
}
