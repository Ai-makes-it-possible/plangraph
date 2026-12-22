//! Where the next disk hygiene pass starts, kept in the state folder.
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

pub(super) const FILE: &str = "disk-hygiene-cursor.json";

/// Positions of the discovery and check stages after a window cut them.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Cursor {
    /// The discovery roots `next_root` counts in. Another list starts at its first root.
    pub roots: Vec<String>,
    pub next_root: usize,
    /// Last candidate the check window reached; the next pass checks the ones after it first.
    pub check_after: Option<Vec<u8>>,
}

impl Cursor {
    /// Read the stored position. A missing file is a first pass; a damaged or unreadable one
    /// also starts at the first root, is named in the report and is removed.
    pub fn load(state: Option<&Path>, skipped: &mut Vec<String>) -> Self {
        let Some(path) = state.map(|state| state.join(FILE)) else {
            return Self::default();
        };
        let read = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Self::default(),
            Err(error) => Err(error),
        };
        read.unwrap_or_else(|error| {
            skipped.push(format!(
                "disk hygiene cursor unusable, starting at the first root: {error}"
            ));
            if let Err(error) = fs::remove_file(&path) {
                skipped.push(format!("disk hygiene cursor not removed: {error}"));
            }
            Self::default()
        })
    }

    /// Publish a changed position atomically. A failed write costs the position, not the pass.
    pub fn store(&self, before: &Self, state: Option<&Path>, skipped: &mut Vec<String>) {
        let Some(state) = state.filter(|_| self != before) else {
            return;
        };
        let written = serde_json::to_vec(self)
            .map_err(io::Error::other)
            .and_then(|bytes| {
                crate::run::record_io::atomic_write_private(&state.join(FILE), &bytes)
            });
        if let Err(error) = written {
            skipped.push(format!("disk hygiene cursor not written: {error}"));
        }
    }

    /// The root this pass starts with: the stored one, while the list of roots is the same.
    pub fn first_root(&self, roots: &[String]) -> usize {
        if self.roots == roots && self.next_root < roots.len() {
            self.next_root
        } else {
            0
        }
    }

    /// Record the root the next pass starts with. A finished pass stores no list.
    pub fn resume_at(&mut self, next: usize, roots: &[String]) {
        self.next_root = next;
        self.roots = if next == 0 { vec![] } else { roots.to_vec() };
    }
}
