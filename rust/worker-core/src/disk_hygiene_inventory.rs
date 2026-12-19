//! The versioned hygiene reader protocol and path protection checks.
use super::*;
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::PathBuf,
};

/// Versioned process paths. Byte arrays preserve paths that are not UTF-8.
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HygieneInventory {
    version: u8,
    pub(crate) cwds: BTreeSet<Vec<u8>>,
    pub(crate) open_paths: BTreeSet<Vec<u8>>,
    pub(crate) cargo_targets: BTreeSet<Vec<u8>>,
    /// Reader fault when process evidence may be incomplete.
    #[serde(skip)]
    pub degraded: Option<String>,
    /// Same-user processes with missing evidence in the fallback scan.
    #[serde(skip)]
    pub unreadable_own_processes: usize,
    /// PIDs omitted by the unprivileged reader.
    #[serde(default)]
    pub skipped_processes: usize,
}

fn paths(bytes: &BTreeSet<Vec<u8>>) -> impl Iterator<Item = &Path> {
    bytes
        .iter()
        .map(|bytes| Path::new(OsStr::from_bytes(bytes)))
}

impl Default for HygieneInventory {
    fn default() -> Self {
        Self {
            version: 1,
            cwds: BTreeSet::new(),
            open_paths: BTreeSet::new(),
            cargo_targets: BTreeSet::new(),
            degraded: None,
            unreadable_own_processes: 0,
            skipped_processes: 0,
        }
    }
}

impl HygieneInventory {
    pub(crate) fn merge(&mut self, mut row: Self) {
        self.cwds.append(&mut row.cwds);
        self.open_paths.append(&mut row.open_paths);
        self.cargo_targets.append(&mut row.cargo_targets);
        self.unreadable_own_processes += row.unreadable_own_processes;
    }

    /// Decode and validate the path inventory returned by a process reader.
    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let rows: Self = serde_json::from_slice(bytes).map_err(|_| invalid_inventory())?;
        if rows.version != 1
            || rows.references().any(|path| {
                !path.is_absolute()
                    || path.as_os_str().as_bytes().contains(&0)
                    || path
                        .components()
                        .any(|part| part == std::path::Component::ParentDir)
            })
        {
            return Err(invalid_inventory());
        }
        Ok(rows)
    }

    fn references(&self) -> impl Iterator<Item = &Path> {
        paths(&self.cwds)
            .chain(paths(&self.open_paths))
            .chain(self.cargo_targets())
    }

    /// Explicit Cargo allocation roots observed in process environments.
    pub fn cargo_targets(&self) -> impl Iterator<Item = &Path> {
        paths(&self.cargo_targets)
    }

    /// Require complete process evidence before scheduled removal.
    pub fn require_complete(self) -> io::Result<Self> {
        match &self.degraded {
            Some(reason) => Err(io::Error::other(reason.clone())),
            None => Ok(self),
        }
    }

    /// Keep a scope with a known reference or unresolved foreign access.
    pub fn blocks(&self, scope: &Path) -> bool {
        self.blocking_reason(scope, Path::new(""), &[]).is_some()
    }

    pub(crate) fn blocking_reason(
        &self,
        scope: &Path,
        lease: &Path,
        nested: &[PathBuf],
    ) -> Option<&'static str> {
        let referenced = paths(&self.cwds)
            .chain(self.cargo_targets())
            .chain(paths(&self.open_paths).filter(|path| *path != lease))
            .any(|path| path.starts_with(scope) && !nested.iter().any(|n| path.starts_with(n)));
        if referenced {
            Some("busy")
        } else if self.degraded.is_some() && !isolated_from_other_uids(scope) {
            Some("probe_unavailable")
        } else {
            None
        }
    }
}

/// An owned directory without group or other access gates traversal to its descendants.
/// Use canonical paths so an apparently private component cannot mask a symlink.
fn isolated_from_other_uids(scope: &Path) -> bool {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    scope.is_absolute()
        && scope.canonicalize().ok().as_deref() == Some(scope)
        && scope.ancestors().any(|dir| {
            dir.symlink_metadata()
                .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0)
        })
}
