//! The real disks of one computer, with their use: what `df` shows of the places that hold data.
use super::agent_view::why;
use super::agent_view_resources::{gib, watched, Early, Sources};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    thread,
    time::Instant,
};

#[path = "agent_view_drive_limits.rs"]
mod drive_limits;
use drive_limits::DriveContext;

/// Bytes of one file system: all, not in use, and free for an unprivileged writer.
pub(super) struct Size {
    pub(super) total: u64,
    pub(super) free: u64,
    pub(super) available: u64,
}

pub(super) type Sizes = Arc<dyn Fn(&Path) -> io::Result<Size> + Send + Sync>;

/// Anything smaller holds a boot loader or a part of the system, not work.
const SMALLEST: u64 = 1 << 30;

/// File systems that store data; a Windows drive of WSL is told apart by its options.
const LINUX_DATA: [&str; 7] = ["ext2", "ext3", "ext4", "xfs", "btrfs", "zfs", "f2fs"];
const OTHER_DATA: [&str; 7] = ["ntfs", "ntfs3", "fuseblk", "vfat", "exfat", "nfs", "nfs4"];
const SHARED: [&str; 3] = ["cifs", "smb3", "fuse.sshfs"];

/// Below these a mount belongs to the system or passes away, but not below `/run/media`.
const SYSTEM: [&str; 12] = [
    "/usr",
    "/boot",
    "/snap",
    "/proc",
    "/sys",
    "/dev",
    "/run",
    "/tmp",
    "/var/snap",
    "/var/lib/docker",
    "/var/lib/snapd",
    "/mnt/wslg",
];

struct Mount {
    source: String,
    point: PathBuf,
    name: String,
    /// Every place that this disk is mounted at.
    all: Vec<PathBuf>,
    linux: bool,
    windows: Option<char>,
}

pub(super) enum FolderUse {
    Mount,
    Process,
}

/// A path's private place and whether its last component is the account name.
pub(super) fn personal(
    point: &Path,
    home: &Path,
    use_for: FolderUse,
) -> Option<(&'static str, bool)> {
    let last = point.file_name()?;
    let home_name = home.file_name();
    // A nested media directory can directly hold a named volume. Home and Users
    // roots identify account folders at any depth.
    let direct_account = point.parent().is_some_and(|parent| {
        matches!(use_for, FolderUse::Process)
            || ["/media", "/run/media"]
                .iter()
                .any(|root| parent == Path::new(root))
            || parent.ends_with("home")
            || parent.ends_with("Users")
    });
    let last_index = point.iter().count() - 1;
    let mut accounts = point
        .iter()
        .zip(point.iter().skip(1))
        .enumerate()
        .filter_map(|(index, (parent, user))| {
            let place = match parent.to_str()? {
                "home" | "Users" => "home",
                "media" => "media",
                _ => return None,
            };
            Some((place, user, direct_account || index + 1 < last_index))
        })
        .peekable();
    let place = accounts.peek().map(|(place, _, _)| *place);
    if let Some((place, _, _)) = accounts.find(|(_, user, account)| *account && *user == last) {
        return Some((place, true));
    }
    if home_name == Some(last) || (point.starts_with("/root") && last == "root") {
        return Some((place.unwrap_or("home"), true));
    }
    place
        .or_else(|| {
            (point.starts_with("/root") || point.iter().any(|part| home_name == Some(part)))
                .then_some("home")
        })
        .map(|place| (place, false))
}

/// The octal escapes of the mount table, as `\040` for a space.
fn plain(word: &str) -> String {
    let bytes = word.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'\\')
            .then(|| word.get(at + 1..at + 4))
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 4 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A mount label that does not repeat the account in its path.
fn mount_name(point: &Path, home: &Path) -> String {
    match personal(point, home, FolderUse::Mount) {
        Some((place, true)) => place.to_owned(),
        Some((_, false)) => point
            .file_name()
            .unwrap_or(point.as_os_str())
            .to_string_lossy()
            .into(),
        None => point.to_string_lossy().into(),
    }
}

/// The disk that one line of the mount table mounts, if it is one.
fn mount(line: &str, home: &Path) -> Option<Mount> {
    let mut words = line.split_ascii_whitespace();
    let (source, point) = (plain(words.next()?), plain(words.next()?));
    let (kind, options) = (words.next()?, words.next()?);
    let drive = kind == "drvfs" || (kind == "9p" && options.contains("aname=drvfs"));
    let linux = LINUX_DATA.contains(&kind);
    let data = drive || linux || OTHER_DATA.contains(&kind) || SHARED.contains(&kind);
    let point = PathBuf::from(point);
    let system = !point.starts_with("/run/media")
        && (SYSTEM.iter().any(|root| point.starts_with(root))
            || point
                .to_string_lossy()
                .starts_with("/mnt/wsl/docker-desktop"));
    if !data || system {
        return None;
    }
    let windows = match source.as_bytes() {
        [letter, b':', ..] if drive && letter.is_ascii_alphabetic() => {
            Some(char::from(letter.to_ascii_uppercase()))
        }
        _ => None,
    };
    let name = windows.map_or_else(|| mount_name(&point, home), |letter| format!("{letter}:"));
    Some(Mount {
        source,
        all: vec![point.clone()],
        point,
        name,
        linux,
        windows,
    })
}

/// The disks of a mount table, each once, at its shortest mount point, under names that
/// tell them apart.
fn mounts(table: &str, home: &Path) -> Vec<Mount> {
    let mut found: Vec<Mount> = Vec::new();
    for new in table.lines().filter_map(|line| mount(line, home)) {
        match found.iter_mut().find(|old| old.source == new.source) {
            Some(old) => {
                let mut all = std::mem::take(&mut old.all);
                all.extend(new.all.iter().cloned());
                if new.point.as_os_str().len() < old.point.as_os_str().len() {
                    *old = new;
                }
                old.all = all;
            }
            None => found.push(new),
        }
    }
    found
}

/// Locate a folder on the deepest disk mount or alias that contains it.
fn holder<'a>(mounts: &'a [Mount], folder: &Path) -> Option<(usize, &'a Path)> {
    mounts
        .iter()
        .enumerate()
        .flat_map(|(index, disk)| disk.all.iter().map(move |at| (index, at.as_path())))
        .filter(|(_, at)| folder.starts_with(at))
        .max_by_key(|(_, at)| at.as_os_str().len())
}

/// Keep labels unique even when a mount is masked to a name already in the list.
fn unique(named: &mut HashSet<String>, name: &str) -> String {
    if named.insert(name.to_owned()) {
        return name.to_owned();
    }
    (2..)
        .map(|i| format!("{name} {i}"))
        .find(|candidate| named.insert(candidate.clone()))
        .expect("a vacant disk name")
}

/// One row per disk of `table`. `watched` gives the folders that admission writes to; it is
/// asked beside the disks, and the rows go to `early` before its answer, which may never come.
/// A disk that does not answer by `until` keeps its row and says why.
fn read_early(
    table: &str,
    home: &Path,
    watched: impl FnOnce() -> Vec<PathBuf> + Send,
    until: Instant,
    sizes: Sizes,
    early: &dyn Fn(&[Value]),
    context: DriveContext<'_>,
) -> Vec<Value> {
    let found = mounts(table, home);
    let asked: Vec<_> = found
        .iter()
        .map(|disk| {
            let (sent, answer) = mpsc::channel();
            let (point, sizes) = (disk.point.clone(), sizes.clone());
            thread::spawn(move || {
                let _ = sent.send(sizes(&point));
            });
            answer
        })
        .collect();
    thread::scope(|scope| {
        let marked = scope.spawn(watched);
        let sizes: Vec<_> = asked
            .into_iter()
            .map(|answer| {
                answer
                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                    .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
            })
            .collect();
        let project = |drives: &[_], root: &dyn Fn() -> Option<char>| {
            let context = DriveContext { root, ..context };
            let (limits, missing) =
                drive_limits::limits(&found, table, home, &context, drives, until);
            let mut named = HashSet::new();
            let (points, mut rows): (Vec<_>, Vec<_>) = found
                .iter()
                .zip(&sizes)
                .zip(&limits)
                .enumerate()
                .filter_map(|(index, ((disk, size), limit))| {
                    let name = unique(&mut named, &disk.name);
                    let backing = disk.windows.is_some_and(|letter| {
                        limits.iter().any(|info| info.backing == Some(letter))
                    });
                    if size.as_ref().is_ok_and(|size| size.total < SMALLEST)
                        && limit.floor.is_none()
                        && !backing
                    {
                        return None;
                    }
                    let number =
                        |bytes: fn(&Size) -> u64| size.as_ref().ok().map(|s| gib(bytes(s)));
                    let letter = |drive: char| format!("{drive}:");
                    let row = json!({"name":name,
                    "used_gb":number(|s| s.total.saturating_sub(s.free)),
                    "free_gb":number(|s| s.available),
                    "total_gb":number(|s| s.total),
                    "limit_gb":size.as_ref().ok().and(limit.floor),
                    "windows_drive":disk.windows.map(letter),
                    "backing_drive":limit.backing.map(letter),
                    "backing_unknown":limit.unknown,
                    "profiled":limit.floor.is_some(),
                    "watched":false, "not_used":limit.not_used,
                    "reason":size.as_ref().err().map(why)});
                    Some((index, row))
                })
                .unzip();
            drive_limits::cap(&mut rows);
            for (name, reason) in missing {
                rows.push(
                    json!({"name":unique(&mut named, &name), "used_gb":null, "free_gb":null,
                "total_gb":null, "limit_gb":null, "usable_free_gb":null, "windows_drive":null,
                "backing_drive":null, "backing_unknown":false, "profiled":true, "watched":false, "not_used":null, "reason":reason}),
                );
            }
            (points, rows)
        };
        let mut measured = project(&[], &|| None);
        // Hand over measured rows before reading the checkout or Windows registry.
        early(&measured.1);
        let drives = (context.drives)();
        if !drives.is_empty() || context.wsl {
            measured = project(&drives, context.root);
        }
        let (points, mut rows) = measured;
        let folders = marked.join().unwrap_or_default();
        let marked: Vec<_> = folders
            .iter()
            .filter_map(|folder| holder(&found, folder).map(|(index, _)| index))
            .collect();
        for (index, row) in points.into_iter().zip(&mut rows) {
            row["watched"] = marked.contains(&index).into();
        }
        rows
    })
}

#[cfg(unix)]
fn statvfs(point: &Path) -> io::Result<Size> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(point.as_os_str().as_bytes())?;
    // SAFETY: a zeroed statvfs is valid to write, and the path ends in a null byte.
    let mut found: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers live through the call, which writes only into `found`.
    if unsafe { libc::statvfs(path.as_ptr(), &mut found) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // The widths of these fields differ between systems.
    #[allow(clippy::unnecessary_cast)]
    let bytes = |blocks| (blocks as u64).saturating_mul(found.f_frsize as u64);
    Ok(Size {
        total: bytes(found.f_blocks),
        free: bytes(found.f_bfree),
        available: bytes(found.f_bavail),
    })
}

#[cfg(not(unix))]
fn statvfs(_: &Path) -> io::Result<Size> {
    Err(io::ErrorKind::Unsupported.into())
}

/// The disks as one section of a measurement; `used` counts them, so it is never cut off for
/// lack of a number.
pub(super) fn section(from: &Sources, early: &Early) -> Value {
    let Ok(table) = fs::read_to_string("/proc/self/mounts") else {
        return json!({"used":0,"rows":null});
    };
    let wsl = fs::read_to_string("/proc/sys/kernel/osrelease")
        .is_ok_and(|release| pg_worker_core::wsl::is_wsl(&release));
    let root = || pg_worker_core::wsl::root_drive(&from.state, from.until);
    section_from_mounts(
        from,
        early,
        &table,
        wsl,
        Arc::new(statvfs),
        || watched(from),
        &root,
    )
}

/// Measure the disk section with the captured mount table and its filesystem probes.
fn section_from_mounts(
    from: &Sources,
    early: &Early,
    table: &str,
    wsl: bool,
    sizes: Sizes,
    folders: impl FnOnce() -> Vec<PathBuf> + Send,
    root: &dyn Fn() -> Option<char>,
) -> Value {
    let part = |rows: &[Value]| json!({"used":rows.len(),"rows":rows});
    let ahead = |rows: &[Value]| early(part(rows));
    part(&read_early(
        table,
        &from.home,
        folders,
        from.until,
        sizes,
        &ahead,
        DriveContext {
            drives: &|| {
                from.host
                    .profile()
                    .map_or_else(Vec::new, |profile| profile.drives)
            },
            root,
            wsl,
            exists: Path::is_dir,
        },
    ))
}

#[cfg(test)]
#[path = "agent_view_disks_tests.rs"]
mod tests;
