//! Name the pull requests of refused keys from the published index.
use super::report::{IndexedLanding, Proposals};
use super::{Result, Session};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

impl Session<'_> {
    /// Recover candidate PR associations for refusals whose Keeper rows contain only a key.
    pub(super) fn indexed_landings(
        &self,
        proposals: &Proposals,
    ) -> Result<BTreeMap<String, BTreeSet<IndexedLanding>>> {
        let keys = proposals.refusal_keys();
        let mut landings: BTreeMap<String, BTreeSet<IndexedLanding>> = BTreeMap::new();
        if keys.is_empty() {
            return Ok(landings);
        }
        let py = self.py;
        let bundle = self.refresh.attr("_bundle")?;
        let warmed = bundle.method("get", &[&py.text("_warmed")?])?;
        let verified = bundle.method("get", &[&py.text("_landings")?])?;
        let projects = py
            .module("builtins")?
            .method("list", &[&warmed.method("keys", &[])?])?;
        let projects: Vec<String> = projects.decode_json()?;
        let empty = py.module("builtins")?.method("list", &[])?;
        for project in projects {
            let project_name = py.text(&project)?;
            let index = warmed.method("get", &[&project_name])?;
            let commits = index.method("get", &[&py.text("commits")?])?;
            for key in &keys {
                let bare = key.split_once(':').map_or(*key, |(_, bare)| bare);
                for name in BTreeSet::from([*key, bare]) {
                    let records = commits.method("get", &[&py.text(name)?, &empty])?;
                    let records: Vec<Value> = records.decode_json()?;
                    for record in records {
                        if let Some(sha) =
                            record["merge"]["sha"].as_str().or(record["sha"].as_str())
                        {
                            let identity = py.arguments(&[&project_name, &py.text(sha)?])?;
                            let observation = verified.method("get", &[&identity])?;
                            let pr = if observation.truth()? {
                                let observation: Value = observation.tuple_at(0)?.decode_json()?;
                                observation["pr"].as_u64()
                            } else {
                                None
                            };
                            landings
                                .entry((*key).to_owned())
                                .or_default()
                                .insert(IndexedLanding {
                                    project: project.clone(),
                                    pr: pr.or(record["merge"]["pr"].as_u64()),
                                    sha: sha.to_owned(),
                                });
                        }
                    }
                }
            }
        }
        Ok(landings)
    }
}
