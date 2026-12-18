//! Resolve a pinned default tip's ancestry once for the lane refs observed by Keeper.
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
pub(super) struct Request {
    repo: PathBuf,
    target: String,
    tips: BTreeSet<String>,
    timeout_seconds: Option<f64>,
}

impl Request {
    /// Omit unknown tips so Keeper can run its normal ancestry check for them.
    pub(super) fn read(self) -> Value {
        let mut opened = 0;
        let budget = self.timeout_seconds.unwrap_or(20.).clamp(0., 20.);
        let deadline = Instant::now() + Duration::from_secs_f64(budget);
        let codes = self.observe(&mut opened, deadline).unwrap_or_default();
        json!({ "codes": codes, "repository_opens": opened, "git_processes": 0 })
    }

    /// Read the commit graph and classify all supplied tips using one object store.
    fn observe(&self, opened: &mut u8, deadline: Instant) -> Option<BTreeMap<&str, u8>> {
        let repo = gix::open_opts(&self.repo, gix::open::Options::isolated()).ok()?;
        *opened = 1;
        if repo.is_shallow().ok()?
            || repo
                .references()
                .ok()?
                .prefixed("refs/replace/")
                .ok()?
                .next()
                .is_some()
        {
            return None;
        }
        let target = gix::ObjectId::from_hex(self.target.as_bytes()).ok()?;
        let mut reachable = HashSet::new();
        for commit in repo.rev_walk([target]).all().ok()? {
            if Instant::now() >= deadline {
                return None;
            }
            reachable.insert(commit.ok()?.id);
        }
        Some(
            self.tips
                .iter()
                .filter_map(|tip| {
                    let id = gix::ObjectId::from_hex(tip.as_bytes()).ok()?;
                    if reachable.contains(&id) {
                        Some((tip.as_str(), 0))
                    } else {
                        repo.find_commit(id).ok().map(|_| (tip.as_str(), 1))
                    }
                })
                .collect(),
        )
    }
}
