//! Persist successful merge-scope cursors and unresolved deliveries.
use super::{Result, Scope};
use pg_worker_core::{lockfile, run::record_io};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::Path,
};

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::keeper_policy) struct Ledger {
    version: u8,
    revision: u64,
    repositories: BTreeMap<String, Cursor>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::keeper_policy) struct Cursor {
    pub(in crate::keeper_policy) tip: String,
    pub(in crate::keeper_policy) unresolved: BTreeSet<String>,
}

impl Ledger {
    /// Read the last complete generation. An unreadable or invalid file is never reset.
    pub(in crate::keeper_policy) fn read(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    revision: 0,
                    repositories: BTreeMap::new(),
                })
            }
            Err(error) => return Err(format!("read merge scope cursor: {error}")),
        };
        let ledger: Self = serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid merge scope cursor state: {error}"))?;
        if ledger.version != 1
            || ledger.repositories.values().any(|cursor| {
                gix::ObjectId::from_hex(cursor.tip.as_bytes()).is_err()
                    || cursor.unresolved.iter().any(|key| !super::valid_key(key))
            })
        {
            return Err("invalid merge scope cursor state".into());
        }
        Ok(ledger)
    }

    /// Return the immutable cursor for each repository in the last completed generation.
    pub(in crate::keeper_policy) fn repositories(&self) -> &BTreeMap<String, Cursor> {
        &self.repositories
    }

    /// Atomically settle verified scopes after the caller completes all of its pages.
    pub(in crate::keeper_policy) fn commit<'a>(
        &self,
        path: &Path,
        scopes: impl IntoIterator<Item = (&'a str, &'a Scope)>,
    ) -> Result<()> {
        let lock = crate::merge_close_unit::lock_path(path)
            .ok_or("missing merge scope cursor filename")?;
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            record_io::ensure_private_dir(parent)
                .map_err(|error| format!("create cursor directory: {error}"))?;
        }
        let _guard = lockfile::try_lock(&lock)
            .map_err(|error| format!("lock merge scope cursor: {error}"))?
            .ok_or("another pass is settling the merge scope cursor")?;
        if &Self::read(path)? != self {
            return Err("merge scope cursor changed during the pass".into());
        }
        let mut repositories = self.repositories.clone();
        for (project, scope) in scopes {
            if let Some(current) = repositories.get(project) {
                if current.tip != scope.cursor {
                    return Err(format!(
                        "merge scope cursor for {project} changed before settlement"
                    ));
                }
            }
            repositories.insert(
                project.to_owned(),
                Cursor {
                    tip: scope.tip.clone(),
                    unresolved: scope.keys.clone(),
                },
            );
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or("merge scope cursor revision overflow")?;
        let next = Self {
            version: 1,
            revision,
            repositories,
        };
        let bytes = serde_json::to_vec(&next)
            .map_err(|error| format!("encode merge scope cursor: {error}"))?;
        record_io::atomic_write_private(path, &bytes)
            .map_err(|error| format!("write merge scope cursor: {error}"))
    }
}

#[cfg(test)]
#[test]
fn merge_scope_cursor_settles_only_a_successful_current_generation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cursor.json");
    let base = "a".repeat(40);
    let tip = "b".repeat(40);
    let next = "c".repeat(40);
    let scope = |cursor: &str, tip: &str, unresolved: &[&str]| Scope {
        cursor: cursor.into(),
        tip: tip.into(),
        keys: unresolved.iter().map(|key| (*key).to_owned()).collect(),
    };
    let stale = Ledger::read(&path).unwrap();
    assert!(
        !path.exists(),
        "taking a cursor snapshot must not advance it"
    );
    let writer = Ledger::read(&path).unwrap();
    writer
        .commit(
            &path,
            [
                ("demo", &scope(&base, &tip, &["demo:RETRY"])),
                ("peer", &scope(&base, &base, &["peer:LATER"])),
            ],
        )
        .unwrap();

    let bytes = std::fs::read(&path).unwrap();
    assert!(stale
        .commit(&path, [("demo", &scope(&base, &next, &[]))])
        .is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let stored: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(stored["repositories"]["demo"]["tip"], tip);
    assert_eq!(
        stored["repositories"]["demo"]["unresolved"],
        serde_json::json!(["demo:RETRY"])
    );
    assert_eq!(stored["repositories"]["peer"]["tip"], base);

    let restarted = Ledger::read(&path).unwrap();
    assert!(restarted
        .commit(&path, [("demo", &scope(&base, &next, &[]))])
        .is_err());
    restarted
        .commit(&path, [("demo", &scope(&tip, &next, &["demo:WAIT"]))])
        .unwrap();
    let updated: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(updated["repositories"]["demo"]["tip"], next);
    assert_eq!(
        updated["repositories"]["demo"]["unresolved"],
        serde_json::json!(["demo:WAIT"])
    );
    assert_eq!(
        updated["repositories"]["peer"],
        stored["repositories"]["peer"]
    );
}
