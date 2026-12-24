//! The real disks of one computer, with their use: what `df` shows of the places that hold data.
use super::agent_view::why;
use super::agent_view_resources::{gib, watched, Early, Sources};
use serde_json::{json, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    thread,
    time::Instant,
};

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
const DATA: [&str; 14] = [
    "ext2", "ext3", "ext4", "xfs", "btrfs", "zfs", "f2fs", "ntfs", "ntfs3", "fuseblk", "vfat",
    "exfat", "nfs", "nfs4",
];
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

/// The disk that one line of the mount table mounts, if it is one.
fn mount(line: &str) -> Option<Mount> {
    let mut words = line.split_ascii_whitespace();
    let (source, point) = (plain(words.next()?), plain(words.next()?));
    let (kind, options) = (words.next()?, words.next()?);
    let drive = kind == "drvfs" || (kind == "9p" && options.contains("aname=drvfs"));
    let data = drive || DATA.contains(&kind) || SHARED.contains(&kind);
    let point = PathBuf::from(point);
    let system = !point.starts_with("/run/media")
        && (SYSTEM.iter().any(|root| point.starts_with(root))
            || point
                .to_string_lossy()
                .starts_with("/mnt/wsl/docker-desktop"));
    if !data || system {
        return None;
    }
    // A mount below a home or a removable medium holds a user's name in its path.
    let personal = ["/home", "/Users", "/root", "/media", "/run/media"]
        .iter()
        .any(|root| point.starts_with(root) && point != Path::new(root));
    let name = match source.get(..2) {
        Some(letter) if drive && letter.ends_with(':') => letter.to_owned(),
        _ if personal => point.file_name()?.to_string_lossy().into_owned(),
        _ => point.to_string_lossy().into_owned(),
    };
    Some(Mount {
        source,
        point,
        name,
    })
}

/// The disks of a mount table, each once, at its shortest mount point.
fn mounts(table: &str) -> Vec<Mount> {
    let mut found: Vec<Mount> = Vec::new();
    for new in table.lines().filter_map(mount) {
        match found.iter_mut().find(|old| old.source == new.source) {
            Some(old) if new.point.as_os_str().len() < old.point.as_os_str().len() => *old = new,
            Some(_) => {}
            None => found.push(new),
        }
    }
    found
}

/// One row per disk of `table`. `watched` gives the folders that admission writes to; it is
/// called once the disks have been asked, so that a slow answer costs no disk its numbers. A
/// disk that does not answer by `until` keeps its row and says why.
pub(super) fn read(
    table: &str,
    watched: impl FnOnce() -> Vec<PathBuf>,
    until: Instant,
    sizes: Sizes,
) -> Vec<Value> {
    let found = mounts(table);
    let holder = |folder: &PathBuf| {
        found
            .iter()
            .filter(|disk| folder.starts_with(&disk.point))
            .max_by_key(|disk| disk.point.as_os_str().len())
            .map(|disk| disk.point.clone())
    };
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
    let marked: Vec<_> = watched().iter().filter_map(holder).collect();
    found
        .iter()
        .zip(asked)
        .filter_map(|(disk, answer)| {
            let size = answer
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
            if size.as_ref().is_ok_and(|size| size.total < SMALLEST) {
                return None;
            }
            let number = |bytes: fn(&Size) -> u64| size.as_ref().ok().map(|s| gib(bytes(s)));
            Some(json!({"name":disk.name,
                "used_gb":number(|s| s.total.saturating_sub(s.free)),
                "free_gb":number(|s| s.available),
                "total_gb":number(|s| s.total),
                "watched":marked.contains(&disk.point),
                "reason":size.as_ref().err().map(why)}))
        })
        .collect()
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
pub(super) fn section(from: &Sources, _: &Early) -> Value {
    let Ok(table) = fs::read_to_string("/proc/self/mounts") else {
        return json!({"used":0,"rows":null});
    };
    let rows = read(&table, || watched(from), from.until, Arc::new(statvfs));
    json!({"used":rows.len(),"rows":rows})
}

#[cfg(test)]
#[path = "agent_view_disks_tests.rs"]
mod tests;
