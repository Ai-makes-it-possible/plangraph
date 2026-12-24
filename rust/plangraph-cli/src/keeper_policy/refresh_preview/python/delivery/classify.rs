//! Attribute changed paths to the authored commits of one immutable landing.
use super::plain::{self, PlainLanding};
use crate::keeper_policy::{
    deploy_snapshot::{
        objects::{Objects, Read},
        topology::Topology,
        History,
    },
    refresh_preview::claim_landings::{names_item, Observation},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Instant,
};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Delivery {
    code: BTreeSet<String>,
    /// Items whose own change the landed diff no longer holds.
    reverted: BTreeSet<String>,
    pub(super) plain: Option<PlainLanding>,
}

impl Delivery {
    /// Require the contributing commit's own trailer and qualifying diff.
    pub(super) fn delivers(&self, key: &str, local: bool) -> bool {
        names_item(self.code.iter(), key, local)
    }

    /// The item's commit changed files, but the landing kept none of that change.
    pub(super) fn lost(&self, key: &str, local: bool) -> bool {
        !self.delivers(key, local) && names_item(self.reverted.iter(), key, local)
    }
}

/// Read every requested landing from the same pinned graph within the warming budget.
pub(super) fn classify<'a>(
    repo: &Path,
    head: &str,
    history: &History,
    shas: &'a BTreeSet<String>,
    plain_main: bool,
    fixed: Option<&str>,
    deadline: Instant,
) -> BTreeMap<&'a str, Delivery> {
    let (Ok(mut objects), Ok(topology)) = (
        Objects::open(repo, deadline),
        Topology::new(history, head, deadline),
    ) else {
        return BTreeMap::new();
    };
    let before = fixed.map(|fixed| plain::ancestors(history, fixed));
    shas.iter()
        .filter_map(|sha| {
            let mut delivery = Delivery::default();
            let names = objects.raw_plan_items(sha).ok()?;
            let old = before
                .as_ref()
                .is_some_and(|before| before.contains(sha.as_str()));
            let mut early = BTreeSet::new();
            let landed = Landed::read(&mut objects, sha).ok()?;
            for commit in topology.landing_commits(sha).ok()? {
                // The pinned index retains ancestry but removes cancelled work receipts.
                if history.get(commit)?.1.is_none() {
                    continue;
                }
                let observation = Observation::read(&mut objects, commit).ok()?;
                if observation.delivery_names().is_empty() {
                    continue;
                }
                if !landed.keeps(&mut objects, commit, &observation).ok()? {
                    delivery
                        .reverted
                        .extend(observation.delivery_names().iter().cloned());
                    continue;
                }
                delivery
                    .code
                    .extend(observation.delivery_names().iter().cloned());
                if old {
                    early.extend(observation.code_names().iter().cloned());
                }
            }
            if plain_main && !(names.is_empty() && early.is_empty()) {
                delivery.plain = PlainLanding::from_commit(history.get(sha)?, &names, early);
            }
            Some((sha.as_str(), delivery))
        })
        .collect()
}

type File = Option<(gix::ObjectId, u16)>;

/// What one landing changed against its first parent, records aside.
struct Landed<'a> {
    sha: &'a str,
    base: Option<String>,
    paths: BTreeSet<String>,
    files: Vec<File>,
}

impl<'a> Landed<'a> {
    /// Read the net diff and the files it leaves behind.
    fn read(objects: &mut Objects, sha: &'a str) -> Read<Self> {
        let base = objects.parent(sha)?;
        let paths: BTreeSet<String> = objects
            .first_parent_diff(sha)?
            .iter()
            .map(|(_, path)| path.clone())
            .collect();
        let files = paths
            .iter()
            .map(|path| objects.file(sha, path))
            .collect::<Read<_>>()?;
        Ok(Self {
            sha,
            base,
            paths,
            files,
        })
    }

    /// Whether the net diff still holds a file or a changed line of this commit.
    fn keeps(&self, objects: &mut Objects, commit: &str, own: &Observation) -> Read<bool> {
        if commit == self.sha {
            return Ok(true);
        }
        let parent = objects.parent(commit)?;
        for path in own.work_paths() {
            let after = objects.file(commit, path)?;
            // A renamed file that kept its content still carries the change.
            if after.is_some() && self.files.contains(&after) {
                return Ok(true);
            }
            if !self.paths.contains(path) {
                continue;
            }
            let tip = objects.file(self.sha, path)?;
            if tip == after {
                return Ok(true);
            }
            let before = file_at(objects, parent.as_deref(), path)?;
            let base = file_at(objects, self.base.as_deref(), path)?;
            let [before, after, base, tip] = [
                objects.bytes(before)?,
                objects.bytes(after)?,
                objects.bytes(base)?,
                objects.bytes(tip)?,
            ];
            if !gained(&before, &after).is_disjoint(&gained(&base, &tip))
                || !gained(&after, &before).is_disjoint(&gained(&tip, &base))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The file at `path` before a commit; a root commit has none.
fn file_at(objects: &mut Objects, sha: Option<&str>, path: &str) -> Read<File> {
    sha.map_or(Ok(None), |sha| objects.file(sha, path))
}

/// Lines with a letter or digit that occur more often in `after` than in `before`.
fn gained<'a>(before: &'a [u8], after: &'a [u8]) -> BTreeSet<&'a [u8]> {
    let mut counts = BTreeMap::<&[u8], isize>::new();
    for (text, step) in [(after, 1), (before, -1)] {
        for line in text.split(|byte| *byte == b'\n') {
            if line.iter().any(u8::is_ascii_alphanumeric) {
                *counts.entry(line).or_default() += step;
            }
        }
    }
    counts.retain(|_, count| *count > 0);
    counts.into_keys().collect()
}
