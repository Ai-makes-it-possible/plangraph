//! Classify install duties against the pinned delivery tree and enrolled hosts.
use crate::{
    deploy_manifest::{on_roles, retired_unit, roles::registry_host_roles},
    land::deploy_derive::{deploy_scope_key, duty_units, Index},
};
use pg_worker_core::hosts::HostRegistry;
use serde::{Deserialize, Serialize};
mod admin;
mod rehearsal;
mod selected;
mod startup;
pub(crate) use admin::migrate;
pub(crate) use rehearsal::rehearse;
pub use selected::selected_snapshot;
pub(super) use startup::{verify_decisions, verify_startup};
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
    /// What a later pass needs to classify an unresolved duty again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<serde_json::Value>,
}

/// The host and unit of a duty whose scope could not be read.
const UNRESOLVED: &str = "unresolved";

#[derive(Deserialize, Serialize)]
pub(super) struct HostScope {
    pub named: Vec<String>,
    pub parts: BTreeMap<String, Vec<String>>,
}

impl HostScope {
    /// Resolve path scopes before mapping changed files to concrete installed units.
    fn by_unit<'a>(
        &'a self,
        index: &Index,
        paths: &[(String, String)],
    ) -> BTreeMap<String, (Vec<String>, BTreeSet<&'a String>)> {
        let mut installed = BTreeMap::<_, (Vec<_>, BTreeSet<_>)>::new();
        for (status, path) in paths {
            let names = self.parts.get(deploy_scope_key(path).as_ref());
            for family in index.families_for(status, path) {
                if retired_unit(&family.name) || family.roles.is_empty() {
                    continue;
                }
                for unit in duty_units(&family) {
                    let (roles, part_hosts) = installed.entry(unit.clone()).or_default();
                    roles.extend(family.roles.iter().cloned());
                    part_hosts.extend(names.into_iter().flatten());
                }
            }
        }
        installed
    }
}

impl Classification {
    /// Keep unknown scope visible without manufacturing a deployment duty.
    pub(super) fn unknown(reason: &'static str) -> Self {
        Self {
            disposition: "unknown",
            duties: BTreeSet::new(),
            reason: Some(reason),
            retry: None,
        }
    }

    /// Scope that could not be read is a duty still owed, never the absence of one.
    fn unresolved(reason: &'static str) -> Self {
        let owed = Duty {
            host: UNRESOLVED.to_owned(),
            unit: UNRESOLVED.to_owned(),
        };
        Self {
            disposition: "pending",
            duties: BTreeSet::from([owed]),
            reason: Some(reason),
            retry: None,
        }
    }

    /// Whether the classification stands for a scope nothing has read yet.
    pub(super) fn is_unresolved(&self) -> bool {
        self.duties.iter().any(|duty| duty.host == UNRESOLVED)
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
            return Self::unresolved("manifest_unavailable");
        };
        if index.manifest.is_none() {
            return Self::unknown("manifest_unavailable");
        }
        if non_runtime {
            return if live {
                Self::unknown("live_duty_unresolved")
            } else {
                Self {
                    disposition: "nothing_to_deploy",
                    duties: BTreeSet::new(),
                    reason: None,
                    retry: None,
                }
            };
        }
        let Some(hosts) = registry.and_then(|path| HostRegistry::load(path).ok()) else {
            return Self::unresolved("registry_unavailable");
        };
        let Some(roles) = hosts
            .hosts
            .iter()
            .filter(|host| host.repos.contains_key(project))
            .map(|host| Some((&host.id, registry_host_roles(host).ok()?)))
            .collect::<Option<Vec<_>>>()
        else {
            return Self::unresolved("registry_roles_unavailable");
        };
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
        for (unit, (unit_roles, part_hosts)) in scope.by_unit(&index, paths) {
            let scoped = !scope.named.is_empty() || !part_hosts.is_empty();
            let mut allowed = declared.clone();
            if scope.named.is_empty() {
                for name in part_hosts {
                    match hosts.resolve(name) {
                        Some(host) => {
                            allowed.insert(&host.id);
                        }
                        None => unresolved = true,
                    }
                }
            }
            let mut unit_covered = BTreeSet::new();
            for (host, roles) in &roles {
                if on_roles(&unit_roles, roles) && (!scoped || allowed.contains(host)) {
                    covered.insert(*host);
                    unit_covered.insert(*host);
                    duties.insert(Duty {
                        host: (*host).clone(),
                        unit: unit.clone(),
                    });
                }
            }
            unresolved |= unit_covered.is_empty()
                || (scope.named.is_empty() && !allowed.is_subset(&unit_covered));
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
                retry: None,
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
