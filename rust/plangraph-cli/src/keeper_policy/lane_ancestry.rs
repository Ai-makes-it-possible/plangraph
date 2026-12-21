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
        codes(&repo, &self.target, &self.tips, deadline)
    }
}

/// Create immutable Git memo entries for branch tips relevant to this refresh's candidates.
pub(super) fn memo(
    path: &std::path::Path,
    target: &str,
    slugs: &BTreeSet<String>,
    deadline: Instant,
) -> Option<BTreeMap<String, (u8, &'static str)>> {
    let repo = gix::open_opts(path, gix::open::Options::isolated()).ok()?;
    let refs = repo.references().ok()?;
    let mut tips = BTreeSet::new();
    for (count, reference) in refs.all().ok()?.enumerate() {
        if count >= 5_000 || Instant::now() >= deadline {
            return None;
        }
        let mut reference = reference.ok()?;
        let name = reference.name().as_bstr().to_string();
        let Some(branch) = name
            .strip_prefix("refs/heads/")
            .or_else(|| name.strip_prefix("refs/remotes/"))
        else {
            continue;
        };
        let branch = branch.to_ascii_lowercase();
        if slugs.iter().any(|slug| branch.contains(slug)) {
            if let Ok(id) = reference.peel_to_id() {
                tips.insert(id.to_string());
            }
        }
    }
    if tips.is_empty() {
        return Some(BTreeMap::new());
    }
    let codes = codes(&repo, target, &tips, deadline)?;
    let path = path.to_str()?;
    Some(
        codes
            .into_iter()
            .map(|(tip, code)| {
                let args = [
                    path,
                    "merge-base",
                    "--is-ancestor",
                    "--end-of-options",
                    tip,
                    target,
                ];
                (args.join("\0"), (code, ""))
            })
            .collect(),
    )
}

/// Keep unsupported or unreadable Git ancestry out of the memo.
pub(super) fn codes<'a>(
    repo: &gix::Repository,
    target: &str,
    tips: &'a BTreeSet<String>,
    deadline: Instant,
) -> Option<BTreeMap<&'a str, u8>> {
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
    let target = gix::ObjectId::from_hex(target.as_bytes()).ok()?;
    let mut reachable = HashSet::new();
    for commit in repo.rev_walk([target]).all().ok()? {
        if Instant::now() >= deadline {
            return None;
        }
        reachable.insert(commit.ok()?.id);
    }
    Some(
        tips.iter()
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
