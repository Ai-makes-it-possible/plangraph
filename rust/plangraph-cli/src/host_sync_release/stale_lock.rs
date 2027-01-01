//! A git index lock that nobody holds is moved aside before a release is installed (the run would
//! otherwise fail on it for hours); a lock with a holder, a young one or an unreadable process
//! list is left alone and the run stops with the reason.
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// A lock younger than this may belong to a git command that is starting or ending.
const MIN_AGE: Duration = Duration::from_secs(600);

/// Move a dead `index.lock` of the checkout aside and say so; refuse anything else that is there.
pub(super) fn clear(repo: &Path, state: &Path) -> io::Result<()> {
    let git_dir = super::git(repo, &["rev-parse", "--absolute-git-dir"])?;
    let moved = move_aside(
        &fs::canonicalize(repo)?,
        Path::new(&git_dir),
        Path::new("/proc"),
        &state.join("moved-locks"),
        SystemTime::now(),
    )?;
    if let Some((from, age, to)) = moved {
        let line = format!(
            "moved stale git lock {} (age {} s) to {}",
            from.display(),
            age.as_secs(),
            to.display()
        );
        eprintln!("host-sync: {line}");
        let journal = state.join("moved-locks").join("log");
        let _ = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(journal)
            .and_then(|mut file| io::Write::write_all(&mut file, format!("{line}\n").as_bytes()));
    }
    Ok(())
}

/// The lock's place, age and new place when it was moved; `None` when there is no lock.
fn move_aside(
    repo: &Path,
    git_dir: &Path,
    proc_root: &Path,
    keep: &Path,
    now: SystemTime,
) -> io::Result<Option<(PathBuf, Duration, PathBuf)>> {
    let lock = git_dir.join("index.lock");
    let meta = match fs::symlink_metadata(&lock) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let age = now
        .duration_since(meta.modified()?)
        .unwrap_or(Duration::ZERO);
    if age < MIN_AGE {
        return Err(io::Error::other(format!(
            "git lock {} is only {} s old; it is left in place",
            lock.display(),
            age.as_secs()
        )));
    }
    if let Some(pid) = holder(proc_root, &lock, repo)? {
        return Err(io::Error::other(format!(
            "git lock {} is held by process {pid}; it is left in place",
            lock.display()
        )));
    }
    fs::create_dir_all(keep)?;
    let stamp = chrono::DateTime::<chrono::Utc>::from(now).format("%Y%m%dT%H%M%SZ");
    let target = keep.join(format!("index.lock.{stamp}"));
    // The holding state may sit on another drive than the checkout: write the bytes, then remove.
    if fs::rename(&lock, &target).is_err() {
        fs::write(&target, fs::read(&lock)?)?;
        fs::remove_file(&lock)?;
    }
    Ok(Some((lock, age, target)))
}

/// A living process that has the lock open, or a git process that works in this checkout. An
/// unreadable process list, or a git process of this user whose files cannot be read, refuses;
/// another program that cannot be read is no git command and holds no git lock.
fn holder(proc_root: &Path, lock: &Path, repo: &Path) -> io::Result<Option<u32>> {
    let entries = fs::read_dir(proc_root)
        .map_err(|error| io::Error::other(format!("process list unreadable: {error}")))?;
    let own = fs::metadata("/proc/self")?.uid();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let dir = entry.path();
        let is_git = fs::read_to_string(dir.join("comm")).is_ok_and(|name| name.trim() == "git");
        if is_git && fs::read_link(dir.join("cwd")).is_ok_and(|cwd| cwd.starts_with(repo)) {
            return Ok(Some(pid));
        }
        match fs::read_dir(dir.join("fd")) {
            Ok(fds) => {
                if fds
                    .flatten()
                    .any(|fd| fs::read_link(fd.path()).is_ok_and(|target| target == lock))
                {
                    return Ok(Some(pid));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) if ends_or_ended(&dir) || !is_git => {
                let _ = error;
            }
            Err(error) if fs::metadata(&dir).is_ok_and(|meta| meta.uid() == own) => {
                return Err(io::Error::other(format!(
                    "process {pid} unreadable: {error}"
                )));
            }
            Err(_) => {}
        }
    }
    Ok(None)
}

/// A process that has ended (or is ending) holds no file and cannot be read: not a reason to refuse.
fn ends_or_ended(dir: &Path) -> bool {
    match fs::read_to_string(dir.join("stat")) {
        Err(_) => true,
        Ok(stat) => stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().next().map(str::to_owned))
            .is_none_or(|state| state == "Z" || state == "X"),
    }
}

#[cfg(test)]
#[path = "stale_lock_tests.rs"]
mod tests;
