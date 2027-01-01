//! Detect a link or transcript inventory change while the rest of admission is running.

use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Witness(Vec<(PathBuf, Option<Stamp>, bool)>);

#[derive(PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

impl Stamp {
    fn from(info: fs::Metadata) -> Self {
        Self {
            device: info.dev(),
            inode: info.ino(),
            changed: (info.ctime(), info.ctime_nsec()),
        }
    }
}

/// Sample the same path lookup on both sides of the scan.
fn stamp(path: &Path, follow: bool) -> Option<Option<Stamp>> {
    let info = if follow {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };
    match info {
        Ok(info) => Some(Some(Stamp::from(info))),
        Err(error) if error.kind() == ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

impl Witness {
    /// Watch a resolved file or directory.
    pub(super) fn watch(&mut self, path: &Path) -> Option<()> {
        self.0.push((path.to_owned(), stamp(path, true)?, true));
        Some(())
    }

    /// Watch a job-state entry even when it is absent, malformed or a refused symlink.
    pub(super) fn watch_entry(&mut self, path: &Path) -> Option<()> {
        self.0.push((path.to_owned(), stamp(path, false)?, false));
        Some(())
    }

    pub(super) fn watch_open(&mut self, path: PathBuf, before: fs::Metadata) {
        self.0.push((path, Some(Stamp::from(before)), true));
    }

    pub(super) fn unchanged(&self) -> bool {
        self.0
            .iter()
            .all(|(path, before, follow)| stamp(path, *follow).as_ref() == Some(before))
    }
}
