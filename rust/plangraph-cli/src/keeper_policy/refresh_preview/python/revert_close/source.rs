//! Reads of the decisions document, each used only while the document is unchanged.
use super::super::{transaction::call, Object, Python, Result};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// A value read from the decisions, with what their source held when the read began.
#[derive(Clone)]
pub(super) struct Kept<T> {
    identity: Option<String>,
    pub(super) value: T,
}

impl<T> Kept<T> {
    /// Read from `decisions`. The identity is taken first, so a change during the read shows.
    pub(super) fn read(
        py: &Python,
        decisions: &Object<'_>,
        read: impl FnOnce() -> Result<T>,
    ) -> Result<Self> {
        let identity = identity(py, decisions)?;
        Ok(Self {
            identity,
            value: read()?,
        })
    }

    /// Whether the source still holds what it held; never so when that cannot be told.
    pub(super) fn holds(&self, py: &Python, decisions: &Object<'_>) -> Result<bool> {
        Ok(self.identity.is_some() && self.identity == identity(py, decisions)?)
    }
}

/// The configured file by device, inode, size and modification time. An origin-backed adapter
/// reads the fetched `origin/main` blob instead of that file, so the blob id belongs to it too.
pub(super) fn identity(py: &Python, decisions: &Object<'_>) -> Result<Option<String>> {
    let path = decisions.attr_or_none("_path")?;
    if !path.truth()? {
        return Ok(Some(String::new()));
    }
    let path = py.module("builtins")?.method("str", &[&path])?;
    let path = PathBuf::from(py.decode(&path)?);
    let file = fs::metadata(&path).ok().map(|held| {
        let modified = (held.mtime(), held.mtime_nsec());
        (held.dev(), held.ino(), held.size(), modified)
    });
    if !decisions.attr_or_none("_from_origin")?.truth()? {
        return Ok(Some(format!("{file:?}")));
    }
    Ok(origin_blob(&path).map(|blob| format!("{file:?} {blob}")))
}

fn origin_blob(path: &Path) -> Option<String> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.into());
    let blob = format!("origin/main:./{}", path.file_name()?.to_str()?);
    crate::land::git::out(path.parent()?, &["rev-parse", "--verify", "--quiet", &blob]).ok()
}

/// The rows of the decisions document from one read of at most 10 seconds, `None` when it is
/// unreadable.
pub(super) fn decision_rows<'py>(
    py: &'py Python,
    decisions: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let timing = py.module("plangraph.keeper.timing")?;
    let seconds = timing.method("io_timeout", &[&py.int(10)?])?;
    let budget = timing.method("io_budget", &[&seconds])?;
    py.with(&budget, |_| {
        let rows = call(decisions, "_rows_strict", &[])?;
        if rows.is_none() {
            py.clear_exception();
        }
        Ok(rows)
    })
}
