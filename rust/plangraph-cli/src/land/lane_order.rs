//! The order of one run's delete attempts: a branch whose last attempt did not delete it goes
//! behind the untried ones, so one that keeps failing cannot use up the limit of every run.
use pg_worker_core::run::record_io;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const FILE: &str = "lane-attempts.json";

pub(super) struct Attempts {
    path: PathBuf,
    /// Ref to the time of an attempt that has not deleted it.
    at: BTreeMap<String, u64>,
}

impl Attempts {
    /// The record only orders: a missing or unreadable one starts empty.
    pub fn load(state: &Path) -> Self {
        let path = state.join(FILE);
        let at = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { path, at }
    }

    /// Untried heads keep their order; the others follow, the longest untried first.
    pub fn order(&self, heads: &mut [(String, String)]) {
        heads.sort_by_key(|(reference, _)| self.at.get(reference).copied().unwrap_or(0));
    }

    /// Written before the attempt, so that a run killed during it does not start with it again.
    pub fn began(&mut self, reference: &str) -> Result<(), String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        self.at.insert(reference.into(), now);
        self.save()
    }

    pub fn gone(&mut self, reference: &str) -> Result<(), String> {
        self.at.remove(reference);
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec(&self.at).map_err(|e| e.to_string())?;
        record_io::atomic_write_private(&self.path, &bytes).map_err(|e| e.to_string())
    }
}
