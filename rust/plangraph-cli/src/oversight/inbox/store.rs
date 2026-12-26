//! Publish inbox records atomically and load the newest version of each finding.
use super::{valid_id, Finding, Inbox};
use crate::atomic;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

type Copies = BTreeMap<String, BTreeMap<PathBuf, u64>>;

pub(in crate::oversight) struct Store {
    pub root: PathBuf,
}

impl Store {
    pub fn new(root: &Path) -> Self {
        Self { root: root.into() }
    }

    pub fn read(&self) -> Result<Inbox, String> {
        self.read_copies().map(|(inbox, _)| inbox)
    }

    /// Inventory all physical copies so the next edit can finish an interrupted move.
    fn read_copies(&self) -> Result<(Inbox, Copies), String> {
        let mut inbox = Inbox::default();
        let mut copies = Copies::new();
        for role in entries(&self.root.join("inbox"), true)? {
            let mut paths = entries(&role.join("open"), false)?;
            for month in entries(&role.join("cleared"), true)? {
                paths.extend(entries(&month, false)?);
            }
            for path in paths {
                load_finding(path, &mut inbox, &mut copies)?;
            }
        }
        Ok((inbox, copies))
    }

    /// Edit the inbox within its ordinary atomic write lock budget.
    pub fn edit<T>(&self, edit: impl FnOnce(&mut Inbox) -> Result<T, String>) -> Result<T, String> {
        self.edit_with(atomic::lock, edit)
    }

    /// Give release observations a contention budget independent of other inbox writers.
    pub(in crate::oversight) fn edit_for<T>(
        &self,
        wait: std::time::Duration,
        edit: impl FnOnce(&mut Inbox) -> Result<T, String>,
    ) -> Result<T, String> {
        self.edit_with(
            |path| {
                atomic::lock_for(path, wait).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::WouldBlock {
                        std::io::Error::other("inbox lock is held: contention deadline expired")
                    } else {
                        error
                    }
                })
            },
            edit,
        )
    }

    /// Hold one lock across inbox read, edit and publication.
    fn edit_with<T>(
        &self,
        lock: impl FnOnce(&Path) -> std::io::Result<fs::File>,
        edit: impl FnOnce(&mut Inbox) -> Result<T, String>,
    ) -> Result<T, String> {
        private_dirs(&self.root)?;
        let _lock = lock(&self.root.join("inbox")).map_err(|e| e.to_string())?;
        let (mut inbox, mut copies) = self.read_copies()?;
        let result = edit(&mut inbox)?;
        for (id, finding) in &inbox.findings {
            let mut existing = copies.remove(id).unwrap_or_default();
            for role in &finding.to {
                let path = self.finding_path(role, finding)?;
                if existing.remove(&path) != Some(finding.revision) {
                    write_json(&path, finding)?;
                }
            }
            // All current destinations have a copy before we remove any obsolete one.
            for path in existing.into_keys() {
                match fs::remove_file(path) {
                    Ok(()) => (),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error.to_string()),
                }
            }
        }
        Ok(result)
    }

    fn finding_path(&self, role: &str, finding: &Finding) -> Result<PathBuf, String> {
        if !valid_id(role) || !valid_id(&finding.id) {
            return Err("invalid inbox role or finding identifier".into());
        }
        let root = self.root.join("inbox").join(role);
        let dir = match finding.cleared_at {
            Some(at) => root.join("cleared").join(at.format("%Y-%m").to_string()),
            None => root.join("open"),
        };
        Ok(dir.join(format!("{}.json", finding.id)))
    }
}

/// Index a stored copy and keep its payload if it is the newest revision.
fn load_finding(path: PathBuf, inbox: &mut Inbox, copies: &mut Copies) -> Result<(), String> {
    if path.extension().is_none_or(|ext| ext != "json") {
        return Ok(());
    }
    let Some(finding): Option<Finding> = read_json(&path)? else {
        return Ok(());
    };
    if finding.schema != 1
        || path
            .file_stem()
            .is_none_or(|name| name != finding.id.as_str())
    {
        return Err("invalid finding schema or filename".into());
    }
    copies
        .entry(finding.id.clone())
        .or_default()
        .insert(path, finding.revision);
    if inbox
        .findings
        .get(&finding.id)
        .is_none_or(|old| finding.revision > old.revision)
    {
        inbox.findings.insert(finding.id.clone(), finding);
    }
    Ok(())
}

pub(in crate::oversight) fn entries(dir: &Path, folders: bool) -> Result<Vec<PathBuf>, String> {
    let dir = match fs::read_dir(dir) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.to_string()),
    };
    entry_paths(dir, folders)
}

/// Distinguish an unavailable inventory from one that has no entries.
pub(in crate::oversight) fn required_entries(
    dir: &Path,
    folders: bool,
) -> Result<Vec<PathBuf>, String> {
    entry_paths(
        fs::read_dir(dir).map_err(|error| error.to_string())?,
        folders,
    )
}

fn entry_paths(dir: fs::ReadDir, folders: bool) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for entry in dir {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if (folders && kind.is_dir()) || (!folders && kind.is_file()) {
            paths.push(entry.path());
        }
    }
    Ok(paths)
}

/// Create missing inbox directories with owner-only access.
pub(in crate::oversight) fn private_dirs(path: &Path) -> Result<(), String> {
    pg_worker_core::run::record_io::ensure_private_dir(path).map_err(|error| error.to_string())
}

pub(in crate::oversight) fn read_json<T: DeserializeOwned>(
    path: &Path,
) -> Result<Option<T>, String> {
    atomic::regular(path).map_err(|e| e.to_string())?;
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| e.to_string()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub(in crate::oversight) fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    private_dirs(path.parent().ok_or("state file has no parent")?)?;
    let data = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    atomic::write(path, &data).map_err(|e| e.to_string())
}
