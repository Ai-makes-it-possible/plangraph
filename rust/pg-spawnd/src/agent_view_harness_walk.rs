//! Checkpoint the remaining directories and transcripts of each harness sweep.
use super::LocalPath;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Deserialize, Serialize)]
enum Pending {
    Directory(LocalPath, usize, Option<Resume>),
    Transcript(LocalPath),
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
struct Changed {
    modified: SystemTime,
    identity: Option<(u64, u64)>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Resume {
    offset: Cookie,
    changed: Changed,
}

const DIRECTORY_BATCH: usize = 256;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Walk {
    root: LocalPath,
    pending: VecDeque<Pending>,
    failed: bool,
    #[serde(default)]
    cutoff: Option<i64>,
}

impl Walk {
    /// Begin a sweep once the previous sweep finishes or its root changes.
    pub(super) fn begin(&mut self, root: &Path, depth: usize, cutoff: i64) -> io::Result<i64> {
        // Only the configured root may be a symbolic link. Descendants stay no-follow.
        let root = if fs::symlink_metadata(root).is_ok_and(|meta| meta.is_symlink()) {
            fs::canonicalize(root)?
        } else {
            root.to_owned()
        };
        let root = LocalPath::new(root)?;
        if self.root != root {
            self.root = root.to_owned();
            self.pending.clear();
        }
        if self.pending.is_empty() {
            self.failed = false;
            self.cutoff = Some(cutoff);
            self.pending
                .push_back(Pending::Directory(root, depth, None));
        }
        Ok(*self.cutoff.get_or_insert(cutoff))
    }

    /// Whether the current sweep still has a directory or transcript to visit.
    pub(super) fn pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Keep the cutoff only while this sweep still has work to resume.
    pub(super) fn finish(&mut self) -> bool {
        if !self.pending() {
            self.cutoff = None;
        }
        self.failed || self.pending()
    }

    /// Give an interrupted transcript another turn after the rest of the queued work.
    pub(super) fn retry(&mut self, path: LocalPath) {
        self.pending.push_back(Pending::Transcript(path));
    }

    /// Remember a transcript failure through the end of the current sweep.
    pub(super) fn fail(&mut self) {
        self.failed = true;
    }

    /// Visit one directory or yield one transcript, leaving the rest for the next step.
    pub(super) fn step(&mut self, codex: bool) -> io::Result<Option<LocalPath>> {
        match self.pending.pop_front() {
            Some(Pending::Directory(path, depth, offset)) => {
                let result = self.expand(path, depth, offset, codex);
                self.failed |= result.is_err();
                result.map(|()| None)
            }
            Some(Pending::Transcript(path)) => Ok(Some(path)),
            None => Ok(None),
        }
    }

    /// Visit bounded batches depth-first and restart a directory changed since its cursor.
    fn expand(
        &mut self,
        parent: LocalPath,
        depth: usize,
        resume: Option<Resume>,
        codex: bool,
    ) -> io::Result<()> {
        let before = match changed(parent.path()) {
            Ok(stamp) => stamp,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let offset = resume
            .filter(|at| at.changed == before)
            .map_or(0, |at| at.offset);
        let mut failed = None;
        let mut children = Vec::new();
        let next = directory_batch(parent.path(), offset, |child| {
            let kind = match fs::symlink_metadata(&child) {
                Ok(meta) => meta.file_type(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                Err(error) => {
                    failed = Some(error);
                    return;
                }
            };
            match child_entry(parent.path(), depth, child, kind, codex) {
                Ok(Some(child)) => children.push(child),
                Ok(None) => {}
                Err(error) => failed = Some(error),
            }
        })?;
        let continuation = match changed(parent.path()) {
            Ok(after) if before != after => Some(Pending::Directory(parent, depth, None)),
            Ok(_) => next.map(|offset| {
                Pending::Directory(
                    parent,
                    depth,
                    Some(Resume {
                        offset,
                        changed: before,
                    }),
                )
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if let Some(next) = continuation {
            self.pending.push_front(next);
        }
        for child in children.into_iter().rev() {
            self.pending.push_front(child);
        }
        failed.map_or(Ok(()), Err)
    }
}

/// A checkpoint is specific to the directory identity and its modification time.
fn changed(path: &Path) -> io::Result<Changed> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        Some((metadata.dev(), metadata.ino()))
    };
    #[cfg(not(unix))]
    let identity = None;
    Ok(Changed {
        modified: metadata.modified()?,
        identity,
    })
}

/// Explore the harness layout, including the per-session Claude subagent directory.
fn child_entry(
    parent: &Path,
    depth: usize,
    child: PathBuf,
    kind: fs::FileType,
    codex: bool,
) -> io::Result<Option<Pending>> {
    if depth > 0 && kind.is_dir() {
        return Ok(Some(Pending::Directory(
            LocalPath::new(child)?,
            depth - 1,
            None,
        )));
    }
    if depth != 0 {
        return Ok(None);
    }
    if !codex && kind.is_dir() && parent.file_name().is_none_or(|name| name != "subagents") {
        let mut record = child.as_os_str().to_owned();
        record.push(".jsonl");
        if fs::symlink_metadata(PathBuf::from(record)).is_ok_and(|meta| meta.is_file()) {
            return Ok(Some(Pending::Directory(
                LocalPath::new(child.join("subagents"))?,
                0,
                None,
            )));
        }
    }
    let transcript = kind.is_file()
        && child.extension().is_some_and(|ext| ext == "jsonl")
        && (!codex
            || child
                .file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"rollout-")));
    transcript
        .then(|| LocalPath::new(child).map(Pending::Transcript))
        .transpose()
}

#[cfg(target_os = "linux")]
type Cookie = libc::c_long;
#[cfg(not(target_os = "linux"))]
type Cookie = u64;

/// Within a directory, checkpoint the count of entries already visited.
#[cfg(any(test, not(target_os = "linux")))]
fn portable_batch(
    parent: &Path,
    offset: u64,
    mut observe: impl FnMut(PathBuf),
) -> io::Result<Option<u64>> {
    let skip = usize::try_from(offset).map_err(|_| io::ErrorKind::InvalidData)?;
    let mut entries = fs::read_dir(parent)?.skip(skip);
    for _ in 0..DIRECTORY_BATCH {
        let Some(child) = entries.next() else {
            return Ok(None);
        };
        observe(child?.path());
    }
    Ok(Some(offset + DIRECTORY_BATCH as u64))
}

/// On hosts without native cookies, reopen and advance through the already visited prefix.
#[cfg(not(target_os = "linux"))]
fn directory_batch(
    parent: &Path,
    offset: Cookie,
    observe: impl FnMut(PathBuf),
) -> io::Result<Option<Cookie>> {
    portable_batch(parent, offset, observe)
}

/// Linux directory cookies resume a wide directory without visiting its prefix again.
#[cfg(target_os = "linux")]
fn directory_batch(
    parent: &Path,
    offset: Cookie,
    mut observe: impl FnMut(PathBuf),
) -> io::Result<Option<Cookie>> {
    use std::{
        ffi::{CStr, OsStr},
        os::{
            fd::IntoRawFd,
            unix::{ffi::OsStrExt, fs::OpenOptionsExt},
        },
        ptr::NonNull,
    };
    struct Stream(NonNull<libc::DIR>);
    impl Drop for Stream {
        /// Close the uniquely owned directory stream and its descriptor.
        fn drop(&mut self) {
            // SAFETY: This stream is live and owned by this guard.
            unsafe { libc::closedir(self.0.as_ptr()) };
        }
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)?;
    let fd = file.into_raw_fd();
    // SAFETY: fd is an open directory descriptor. fdopendir takes ownership on success.
    let Some(stream) = NonNull::new(unsafe { libc::fdopendir(fd) }).map(Stream) else {
        let error = io::Error::last_os_error();
        // SAFETY: fdopendir did not take ownership.
        unsafe { libc::close(fd) };
        return Err(error);
    };
    let dir = stream.0.as_ptr();
    if offset != 0 {
        // SAFETY: dir is open and offset is an opaque cookie from this same directory.
        unsafe { libc::seekdir(dir, offset) };
    }
    for _ in 0..DIRECTORY_BATCH {
        // SAFETY: errno refers to this thread and dir is uniquely borrowed for reading.
        let entry = unsafe {
            *libc::__errno_location() = 0;
            libc::readdir(dir)
        };
        if entry.is_null() {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(0) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        // SAFETY: readdir returned a live, NUL-terminated name, used before the next call.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if !matches!(name, b"." | b"..") {
            observe(parent.join(OsStr::from_bytes(name)));
        }
    }
    // SAFETY: dir is an open directory stream and remains open during the call.
    let next = unsafe { libc::telldir(dir) };
    if next == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(next))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The portable implementation bounds new entries and resumes after a saved prefix.
    #[test]
    fn portable_harness_walk_checkpoints_inside_a_wide_directory() {
        let root = tempfile::tempdir().unwrap();
        let wanted: BTreeSet<_> = (0..600)
            .map(|n| {
                let path = root.path().join(format!("rollout-{n}.jsonl"));
                fs::write(&path, "").unwrap();
                path
            })
            .collect();
        let mut found = BTreeSet::new();
        let mut offset = 0;
        for expected in [256, 512, 600] {
            let next =
                portable_batch(root.path(), offset, |path| assert!(found.insert(path))).unwrap();
            assert_eq!(found.len(), expected);
            if let Some(next) = next {
                offset = serde_json::from_value(serde_json::json!(next)).unwrap();
            } else {
                assert_eq!(expected, 600);
            }
        }
        assert_eq!(found, wanted);
    }

    /// A wide Linux directory resumes at its saved position after reopening.
    #[cfg(target_os = "linux")]
    #[test]
    fn harness_discovery_resumes_within_a_wide_directory() {
        let root = tempfile::tempdir().unwrap();
        let mut wanted = BTreeSet::new();
        for n in 0..300 {
            let file = root.path().join(format!("rollout-{n}.jsonl"));
            fs::write(&file, "").unwrap();
            wanted.insert(file);
        }
        let mut found = BTreeSet::new();
        let mut observe = |path| assert!(found.insert(path));
        let next = directory_batch(root.path(), 0, &mut observe)
            .unwrap()
            .unwrap();
        assert!(directory_batch(root.path(), next, observe)
            .unwrap()
            .is_none());
        assert_eq!(found, wanted);
    }

    /// Even if every tick can visit only one entry, a saved sweep reaches every directory.
    #[test]
    fn harness_discovery_resumes_the_saved_frontier() {
        let root = tempfile::tempdir().unwrap();
        let mut wanted = BTreeSet::new();
        for directory in ["one", "two", "three"] {
            let dir = root.path().join(directory);
            fs::create_dir(&dir).unwrap();
            let file = dir.join("rollout-fixture.jsonl");
            fs::write(&file, "").unwrap();
            fs::write(dir.join("unrelated.jsonl"), "").unwrap();
            wanted.insert(file);
        }
        let mut found = BTreeSet::new();
        let mut walk = Walk::default();
        for _ in 0..7 {
            assert_eq!(
                walk.begin(root.path(), 1, 10 + found.len() as i64).unwrap(),
                10
            );
            if let Some(path) = walk.step(true).unwrap() {
                assert!(found.insert(path.into_path()));
            }
            walk = serde_json::from_value(serde_json::to_value(walk).unwrap()).unwrap();
        }
        assert!(!walk.pending());
        assert_eq!(found, wanted);
    }
}
