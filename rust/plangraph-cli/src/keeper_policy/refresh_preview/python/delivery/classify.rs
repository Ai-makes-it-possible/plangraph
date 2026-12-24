//! Attribute changed paths to the authored commits of one immutable landing.
use super::plain::{self, PlainLanding};
use crate::keeper_policy::{
    deploy_snapshot::{objects::Objects, topology::Topology, History},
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
    pub(super) plain: Option<PlainLanding>,
}

impl Delivery {
    /// Require the contributing commit's own trailer and qualifying diff.
    pub(super) fn delivers(&self, key: &str, local: bool) -> bool {
        names_item(self.code.iter(), key, local)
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
            for commit in topology.landing_commits(sha).ok()? {
                // The pinned index retains ancestry but removes cancelled work receipts.
                if history.get(commit)?.1.is_none() {
                    continue;
                }
                let observation = Observation::read(&mut objects, commit).ok()?;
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
