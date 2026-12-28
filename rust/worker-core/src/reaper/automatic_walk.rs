//! Filesystem accounting and repository boundaries shared by automatic cleanup.
use super::{hand_writer::tree_unavailable, unavailable, Cleanup};
use crate::{cleanup_policy, main_target::GitMarkers};
use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

impl Cleanup<'_> {
    /// Measure a cache while refusing every Git repository underneath it.
    pub(super) fn walk(
        &self,
        path: &Path,
        policy: &cleanup_policy::Policy,
        measure: bool,
    ) -> io::Result<u64> {
        self.scan_tree(path, None, policy, measure, &mut Vec::new(), None)
    }

    /// Discover checkout boundaries without following symlinks and count unique file blocks.
    pub(super) fn scan_tree(
        &self,
        path: &Path,
        own_git: Option<&Path>,
        policy: &cleanup_policy::Policy,
        measure: bool,
        nested: &mut Vec<PathBuf>,
        hand_writer: Option<&fs::Metadata>,
    ) -> io::Result<u64> {
        let unreadable = |error: io::Error| match error.kind() {
            _ if hand_writer.is_some() => tree_unavailable(error),
            io::ErrorKind::NotFound => error,
            _ => unavailable("cleanup tree unavailable", error),
        };
        let mut known_git: HashSet<_> = own_git.into_iter().map(Path::to_path_buf).collect();
        let mut pending = vec![path.to_path_buf()];
        let mut bytes = 0u64;
        while let Some(directory) = pending.pop() {
            self.check_time()?;
            let mut markers = GitMarkers::default();
            for entry in fs::read_dir(&directory).map_err(unreadable)? {
                self.check_time()?;
                let entry = entry.map_err(unreadable)?;
                let path = entry.path();
                let name = entry.file_name();
                if cleanup_policy::Policy::contains_reserved_project_name(&name.to_string_lossy()) {
                    return Err(cleanup_policy::protected());
                }
                let meta = fs::symlink_metadata(&path).map_err(unreadable)?;
                if hand_writer
                    .is_some_and(|root| meta.uid() != root.uid() || meta.dev() != root.dev())
                {
                    return Err(io::Error::other(
                        "cleanup tree contains a mount or another owner's file",
                    ));
                }
                if meta.is_dir()
                    && name
                        .to_str()
                        .is_some_and(|name| policy.protects_project_name(name))
                {
                    return Err(cleanup_policy::protected());
                }
                if !known_git.contains(&path) {
                    markers.observe(&name, meta.file_type());
                }
                if meta.is_dir() {
                    pending.push(path);
                } else if measure && meta.is_file() && meta.nlink() == 1 {
                    bytes = bytes.saturating_add(meta.blocks().saturating_mul(512));
                }
            }
            if known_git.contains(&directory) || !markers.is_repository() {
                continue;
            }
            nested.push(directory.clone());
            let marker = directory.join(".git");
            if own_git.is_none()
                || !marker
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_dir())
            {
                return Err(io::Error::other(format!(
                    "nested Git repository cannot be verified: {}",
                    directory.display()
                )));
            }
            known_git.insert(marker);
        }
        Ok(bytes)
    }
}
