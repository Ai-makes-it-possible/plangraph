//! Detect a link or transcript inventory change while the rest of admission is running.

use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Witness(Vec<(PathBuf, Option<Stamp>)>);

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

fn stamp(path: &Path) -> Option<Option<Stamp>> {
    match fs::metadata(path) {
        Ok(info) => Some(Some(Stamp::from(info))),
        Err(error) if error.kind() == ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

impl Witness {
    pub(super) fn watch(&mut self, path: &Path) -> Option<()> {
        self.0.push((path.to_owned(), stamp(path)?));
        Some(())
    }

    pub(super) fn watch_open(&mut self, path: PathBuf, before: fs::Metadata) {
        self.0.push((path, Some(Stamp::from(before))));
    }

    pub(super) fn unchanged(&self) -> bool {
        self.0
            .iter()
            .all(|(path, before)| stamp(path).as_ref() == Some(before))
    }
}
