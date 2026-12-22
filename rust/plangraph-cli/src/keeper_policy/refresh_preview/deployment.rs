//! Classify install duties against the pinned delivery tree and enrolled hosts.
use crate::{
    deploy_manifest::{on_roles, retired_unit, roles::registry_host_roles},
    land::deploy_derive::{duty_units, Index},
};
use pg_worker_core::hosts::HostRegistry;
use serde::{Deserialize, Serialize};
mod admin;
mod rehearsal;
pub(super) use admin::configured_python;
pub(crate) use admin::migrate;
pub(super) use admin::verify_startup;
pub(crate) use rehearsal::rehearse;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(crate) struct Duty {
    pub host: String,
    pub unit: String,
}

#[derive(Debug, Serialize)]
pub(super) struct Classification {
    pub disposition: &'static str,
    pub duties: BTreeSet<Duty>,
    pub reason: Option<&'static str>,
}

#[derive(Deserialize)]
pub(super) struct HostScope {
    pub named: Vec<String>,
    pub parts: BTreeMap<String, Vec<String>>,
}

impl HostScope {
    /// An item-level host declaration takes precedence over a part's scoped host declaration.
    fn for_unit(&self, unit: &str) -> Option<&[String]> {
        (!self.named.is_empty())
            .then_some(self.named.as_slice())
            .or_else(|| {
                self.parts
                    .get(unit)
                    .filter(|hosts| !hosts.is_empty())
                    .map(Vec::as_slice)
            })
    }
}

impl Classification {
    /// Keep unknown scope visible without manufacturing a deployment duty.
    pub(super) fn unknown(reason: &'static str) -> Self {
        Self {
            disposition: "unknown",
            duties: BTreeSet::new(),
            reason: Some(reason),
        }
    }

    /// Classify attributable paths without reading any observed installation state.
    pub(super) fn read(
        pinned: (&Path, &str),
        project: &str,
        paths: &[(String, String)],
        live: bool,
        non_runtime: bool,
        registry: Option<&Path>,
        scope: &HostScope,
    ) -> Self {
        let Ok(index) = Index::at(pinned.0, pinned.1) else {
            return Self::unknown("manifest_unavailable");
        };
        if index.manifest.is_none() {
            return Self::unknown("manifest_unavailable");
        }
        let Some(hosts) = registry.and_then(|path| HostRegistry::load(path).ok()) else {
            return Self::unknown("registry_unavailable");
        };
        let Some(roles) = hosts
            .hosts
            .iter()
            .filter(|host| host.repos.contains_key(project))
            .map(|host| Some((&host.id, registry_host_roles(host).ok()?)))
            .collect::<Option<Vec<_>>>()
        else {
            return Self::unknown("registry_roles_unavailable");
        };
        if non_runtime {
            return if live {
                Self::unknown("live_duty_unresolved")
            } else {
                Self {
                    disposition: "nothing_to_deploy",
                    duties: BTreeSet::new(),
                    reason: None,
                }
            };
        }
        let mut duties = BTreeSet::new();
        let mut unresolved = false;
        let mut declared = BTreeSet::new();
        for name in &scope.named {
            match hosts.resolve(name) {
                Some(host) => {
                    declared.insert(&host.id);
                }
                None => unresolved = true,
            }
        }
        let mut covered = BTreeSet::new();
        for (status, path) in paths {
            for family in index.families_for(status, path) {
                if retired_unit(&family.name) || family.roles.is_empty() {
                    continue;
                }
                for unit in duty_units(&family) {
                    let scoped = scope.for_unit(unit);
                    let mut allowed = BTreeSet::new();
                    for name in scoped.into_iter().flatten() {
                        match hosts.resolve(name) {
                            Some(host) => {
                                allowed.insert(&host.id);
                            }
                            None => unresolved = true,
                        }
                    }
                    let mut matched = false;
                    let mut unit_covered = BTreeSet::new();
                    for (host, roles) in &roles {
                        if on_roles(&family.roles, roles)
                            && (scoped.is_none() || allowed.contains(host))
                        {
                            matched = true;
                            covered.insert(*host);
                            unit_covered.insert(*host);
                            duties.insert(Duty {
                                host: (*host).clone(),
                                unit: unit.clone(),
                            });
                        }
                    }
                    unresolved |= !matched;
                    if scoped.is_some() && scope.named.is_empty() {
                        unresolved |= !allowed.is_subset(&unit_covered);
                    }
                }
            }
        }
        unresolved |= !declared.is_subset(&covered);
        if !duties.is_empty() {
            return Self {
                disposition: "pending",
                duties,
                reason: match (unresolved, live) {
                    (true, true) => Some("deployment_hosts_unresolved; live_evidence_required"),
                    (true, false) => Some("deployment_hosts_unresolved"),
                    (false, true) => Some("live_evidence_required"),
                    (false, false) => None,
                },
            };
        }
        Self::unknown(match (unresolved, live) {
            (true, true) => "deployment_hosts_unresolved; live_duty_unresolved",
            (true, false) => "deployment_hosts_unresolved",
            (false, true) => "live_duty_unresolved",
            (false, false) => "delivery_attribution_unknown",
        })
    }
}

#[cfg(test)]
mod tests;
