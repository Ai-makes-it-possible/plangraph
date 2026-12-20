//! Attribute changed paths to the authored commits of one immutable landing.
use super::plain::PlainLanding;
use crate::keeper_policy::deploy_snapshot::{objects::Objects, topology::Topology, History};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Instant,
};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Delivery {
    names: BTreeSet<String>,
    code: BTreeSet<String>,
    untagged_code: bool,
    pub(super) plain: Option<PlainLanding>,
}

impl Delivery {
    /// Accept an item's own code and the existing untagged single-item case.
    pub(super) fn delivers(&self, key: &str) -> bool {
        let Some(bare) = crate::keeper_policy::refresh_observations::item_id(key) else {
            return false;
        };
        let matches = |name: &String| name == key || name == bare;
        self.code.iter().any(matches)
            || (self.untagged_code && !self.names.is_empty() && self.names.iter().all(matches))
    }
}

/// Read every requested landing from the same pinned graph within the warming budget.
pub(super) fn classify<'a>(
    repo: &Path,
    head: &str,
    history: &History,
    shas: &'a BTreeSet<String>,
    plain_main: bool,
    deadline: Instant,
) -> BTreeMap<&'a str, Delivery> {
    let (Ok(mut objects), Ok(topology)) = (
        Objects::open(repo, deadline),
        Topology::new(history, head, deadline),
    ) else {
        return BTreeMap::new();
    };
    shas.iter()
        .filter_map(|sha| {
            let mut delivery = Delivery::default();
            let names = objects.raw_plan_items(sha).ok()?;
            delivery.names.extend(names.iter().cloned());
            if plain_main && !names.is_empty() {
                delivery.plain = PlainLanding::from_commit(history.get(sha)?, &names);
            }
            for commit in topology.landing_commits(sha).ok()? {
                let names = objects.raw_plan_items(commit).ok()?;
                delivery.names.extend(names.iter().cloned());
                let code = objects
                    .first_parent_diff(commit)
                    .ok()?
                    .iter()
                    .any(|(_, path)| !spec_path(path));
                if code {
                    delivery.untagged_code |= names.is_empty();
                    delivery.code.extend(names.iter().cloned());
                }
            }
            Some((sha.as_str(), delivery))
        })
        .collect()
}

/// Treat only the specification tree and its supporting fragments as spec paths.
fn spec_path(path: &str) -> bool {
    path.starts_with("docs/specs/")
        || path.starts_with("changelog.d/")
        || path
            .strip_prefix("docs-map.d/")
            .is_some_and(|name| name.ends_with(".map") && !name.contains('/'))
}
