//! The openings shown by the last completed fleet view for each role.
use super::Opening;
use crate::oversight::collect::Target;
use crate::oversight::finding::Finding;
use crate::oversight::inbox::{read_json, write_json, Store};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Deserialize, Serialize)]
pub(in crate::oversight) struct Inspected {
    emitter: String,
    id: String,
    check: String,
    key: String,
    pub(super) opening: Opening,
}

impl Inspected {
    pub(super) fn matches(&self, target: &Target, id: &str) -> bool {
        self.emitter == target.id && self.id == id
    }

    pub(super) fn same_cause(&self, mirror: Option<&Finding>) -> bool {
        mirror.is_none_or(|row| row.check == self.check && row.key == self.key)
    }
}

fn path(store: &Store, role: &str) -> PathBuf {
    store.root.join("inspected").join(format!("{role}.json"))
}

pub(super) fn read(store: &Store, role: &str) -> Vec<Inspected> {
    read_json(&path(store, role))
        .unwrap_or_default()
        .unwrap_or_default()
}

/// Publish only rows the view rendered from a fresh, verified emitter.
pub(in crate::oversight) fn save<'a>(
    store: &Store,
    role: &str,
    rows: impl Iterator<Item = (&'a Target, &'a Finding)>,
) -> Result<(), String> {
    let inspected: Vec<_> = rows
        .map(|(target, row)| Inspected {
            emitter: target.id.clone(),
            id: row.id.clone(),
            check: row.check.clone(),
            key: row.key.clone(),
            opening: Opening::from(row),
        })
        .collect();
    write_json(&path(store, role), &inspected)
}
