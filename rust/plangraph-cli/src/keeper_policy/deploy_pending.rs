//! Decide which `host:unit` pairs a merged item still lacks a deployment proof for.
use super::HostScope;
use crate::deploy_manifest::stamp::committed_blob;
use crate::deploy_manifest::{
    on_roles, report, retired_unit, roles, Manifest, UnitEntry, MANIFEST_PATH,
};
use crate::host_sync::release::receipt_health::UnitHealth;
use pg_worker_core::hosts::HostRegistry;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

const UNNAMED: &str = "(hosts unnamed)";

/// Whether the release holds the item's landings, its installed binaries and its unit health.
type Receipt = (bool, BTreeSet<String>, BTreeMap<String, UnitHealth>);

#[derive(Deserialize)]
pub(super) struct Request {
    targets: BTreeSet<String>,
    named: BTreeSet<String>,
    /// Hosts of an aggregate host-sync proof.
    release: BTreeSet<String>,
    /// Hosts each unit's own landed part declares.
    parts: BTreeMap<String, BTreeSet<String>>,
    /// `(host, unit)` pairs the verified deploy rows prove.
    proven: Vec<(Value, Value)>,
    /// Deploy rows of the form `{host, unit, hold: D-id}`.
    holds: Vec<Value>,
    /// Rows of the decisions log and which later decision retires which.
    decisions: (BTreeMap<String, Vec<String>>, BTreeMap<String, String>),
    coverage: BTreeMap<String, Option<Receipt>>,
    repo: Option<PathBuf>,
    head: Option<String>,
    /// The scanned repository is the item's own, so its manifest speaks for every unit.
    own_repo: bool,
}

/// The host registry and the roles the deploy tooling reads from it.
struct Roster {
    registry: HostRegistry,
    local: Option<BTreeSet<String>>,
}

impl Roster {
    /// Keeper's registry; without one no host's roles are known.
    fn load() -> Option<Self> {
        let path = std::env::var_os("PG_LANDING_HOSTS").filter(|path| !path.is_empty())?;
        let registry = HostRegistry::load(&PathBuf::from(path)).ok()?;
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let configured = std::env::var("PG_HOST_ROLES").ok();
        let local = roles::configured_host_roles(&report::config(&home), configured.as_deref())
            .and_then(|found| {
                found.map_or_else(|| roles::registry_host_roles(registry.self_host()), Ok)
            });
        Some(Self {
            local: local.ok().filter(|roles| !roles.is_empty()),
            registry,
        })
    }

    fn roles(&self, name: &str) -> Option<BTreeSet<String>> {
        let host = self.registry.resolve(name)?;
        if host.id == self.registry.self_host().id {
            return self.local.clone();
        }
        roles::registry_host_roles(host)
            .ok()
            .filter(|roles| !roles.is_empty())
    }

    /// The hosts that take releases of this repository.
    fn release_hosts(&self) -> impl Iterator<Item = &String> {
        self.registry
            .hosts
            .iter()
            .filter(|host| host.repos.contains_key("plangraph"))
            .map(|host| &host.id)
    }
}

/// What the manifest of main says about one deploy target.
enum Place {
    /// No manifest to ask, or it cannot tell: every selected host stays.
    Unknown,
    Roles(Vec<String>),
    /// No host is owed this target.
    Nowhere,
}

fn place(manifest: Option<&Manifest>, target: &str, own_repo: bool) -> Place {
    if retired_unit(target) {
        return Place::Nowhere;
    }
    let Some(manifest) = manifest else {
        return Place::Unknown;
    };
    let listed: Vec<(&[String], bool)> = match target.strip_prefix("bin:") {
        Some(name) => manifest
            .binary
            .iter()
            .filter(|entry| entry.bin == name || entry.package == name)
            .map(|entry| (entry.hosts.as_slice(), entry.not_deployed.is_none()))
            .collect(),
        None => manifest
            .unit
            .iter()
            .filter(|entry| is_member(entry, target))
            .map(|entry| (entry.hosts.as_slice(), entry.not_deployed.is_none()))
            .collect(),
    };
    if listed.is_empty() {
        // A crate directory need not name its binary, so only a unit can be called absent.
        return if own_repo && !target.starts_with("bin:") {
            Place::Nowhere
        } else {
            Place::Unknown
        };
    }
    let hosts: Vec<String> = listed
        .iter()
        .filter(|(_, deployed)| *deployed)
        .flat_map(|(hosts, _)| hosts.iter().cloned())
        .collect();
    if hosts.is_empty() {
        Place::Nowhere
    } else {
        Place::Roles(hosts)
    }
}

fn is_member(entry: &UnitEntry, unit: &str) -> bool {
    entry.source_dir() == "deploy/systemd" && entry.files.iter().any(|file| file == unit)
}

/// Whether a decision cell names the unit, by its file name or its family stem.
fn names(row: &str, unit: &str) -> bool {
    let stem = unit.rsplit_once('.').map_or(unit, |(stem, _)| stem);
    row.split('|').nth(3).is_some_and(|cell| {
        cell.split(|c: char| !(c.is_ascii_alphanumeric() || "-_.@".contains(c)))
            .map(|word| word.trim_end_matches('.'))
            .any(|word| word == unit || word == stem)
    })
}

struct Gate {
    request: Request,
    roster: Option<Roster>,
    manifest: Option<Manifest>,
}

impl Gate {
    fn roles(&self, host: &str) -> Option<BTreeSet<String>> {
        self.roster.as_ref()?.roles(host)
    }

    /// One host under its registry id, however a row or note spells it.
    fn id(&self, host: &str) -> String {
        self.roster
            .as_ref()
            .and_then(|roster| roster.registry.resolve(host))
            .map_or_else(|| host.to_owned(), |entry| entry.id.clone())
    }

    fn every_host(&self) -> BTreeSet<String> {
        let mut hosts: BTreeSet<String> = self.request.coverage.keys().cloned().collect();
        if let Some(roster) = &self.roster {
            hosts.extend(roster.release_hosts().cloned());
        }
        hosts
    }

    /// The hosts that owe a proof of `target`.
    fn hosts(&self, target: &str, place: &Place) -> BTreeSet<String> {
        let request = &self.request;
        let mut hosts = if !request.release.is_empty() {
            request.release.clone()
        } else if !request.coverage.is_empty() {
            HostScope {
                named: request.named.clone(),
                reporting: request.coverage.keys().cloned().collect(),
            }
            .required()
        } else {
            request.named.clone()
        };
        if hosts.is_empty() {
            hosts = request.parts.get(target).cloned().unwrap_or_default();
        }
        let Place::Roles(wanted) = place else {
            return hosts;
        };
        let fits = |host: &String| {
            self.roles(host)
                .is_none_or(|roles| on_roles(wanted, &roles))
        };
        let selected: BTreeSet<String> = hosts.iter().filter(|host| fits(host)).cloned().collect();
        if selected.is_empty() && self.roster.is_some() {
            // Naming no holder of the role must not clear a unit that is deployed somewhere.
            return self.every_host().into_iter().filter(fits).collect();
        }
        selected
    }

    /// `None` when the pair is proven or held, else why it is not, where that is known.
    fn gap(&self, host: &str, target: &str) -> Option<Vec<String>> {
        let id = self.id(host);
        let receipt = self
            .request
            .coverage
            .iter()
            .find(|(name, _)| self.id(name) == id)
            .and_then(|(_, receipt)| receipt.as_ref());
        let health = receipt.and_then(|(_, _, units)| units.get(target));
        let failed = health.is_some_and(|health| health.state == "failed");
        let proven = self.request.proven.iter().any(|(name, unit)| {
            unit.as_str() == Some(target) && name.as_str().is_some_and(|name| self.id(name) == id)
        });
        let released = receipt.is_some_and(|(covers, binaries, _)| {
            *covers
                && match target.strip_prefix("bin:") {
                    Some(name) => self.installed(name, binaries),
                    None => health.is_some_and(|health| health.state == "ok"),
                }
        });
        if released || (proven && !failed) {
            return None;
        }
        let mut reasons: Vec<String> = health
            .filter(|health| health.state != "ok")
            .map(|health| state_text(&health.state))
            .into_iter()
            .collect();
        for hold in &self.request.holds {
            if hold["unit"].as_str() != Some(target)
                || hold["host"].as_str().map(|name| self.id(name)) != Some(id.clone())
            {
                continue;
            }
            let Some(decision) = hold["hold"].as_str() else {
                continue;
            };
            // A hold without a refusal satisfies the pair: `?` leaves with no gap.
            let why = self.refusal(decision, target, health)?;
            reasons.push(format!("hold {decision} {why}"));
        }
        Some(reasons)
    }

    fn installed(&self, name: &str, binaries: &BTreeSet<String>) -> bool {
        binaries.contains(name)
            || self.manifest.as_ref().is_some_and(|manifest| {
                manifest
                    .binary
                    .iter()
                    .any(|entry| entry.package == name && binaries.contains(&entry.bin))
            })
    }

    /// Why a hold does not count: the decision must be live and name the unit, and the unit off.
    fn refusal(&self, decision: &str, unit: &str, health: Option<&UnitHealth>) -> Option<String> {
        let (rows, superseded) = &self.request.decisions;
        let Some(rows) = rows.get(decision) else {
            return Some("is not recorded".into());
        };
        if let Some(later) = superseded.get(decision) {
            return Some(format!("is superseded by {later}"));
        }
        if !rows.iter().any(|row| names(row, unit)) {
            return Some("does not name the unit".into());
        }
        health
            .is_some_and(|health| health.on)
            .then(|| "ended: the unit is on".into())
    }
}

fn state_text(state: &str) -> String {
    match state {
        "not_run" => "no successful run since install".into(),
        "timer_inactive" => "timer inactive".into(),
        "unknown" => "unit health unknown".into(),
        state => format!("unit {state}"),
    }
}

impl Request {
    /// The missing pairs, sorted, each with the reason a reader needs.
    pub(super) fn missing(self) -> Vec<String> {
        // A manifest this binary cannot read narrows nothing.
        let manifest = self
            .repo
            .as_deref()
            .zip(self.head.as_deref())
            .and_then(|(repo, head)| committed_blob(repo, head, MANIFEST_PATH).ok().flatten())
            .and_then(|bytes| Manifest::parse(std::str::from_utf8(&bytes).ok()?).ok());
        let gate = Gate {
            roster: Roster::load(),
            manifest,
            request: self,
        };
        let mut missing = BTreeSet::new();
        for target in &gate.request.targets {
            let place = place(gate.manifest.as_ref(), target, gate.request.own_repo);
            if matches!(place, Place::Nowhere) {
                continue;
            }
            let hosts = gate.hosts(target, &place);
            if hosts.is_empty() {
                missing.insert(UNNAMED.to_owned());
            }
            for host in hosts {
                let Some(mut reasons) = gate.gap(&host, target) else {
                    continue;
                };
                if matches!(place, Place::Roles(_)) && gate.roles(&host).is_none() {
                    reasons.insert(0, "roles unreadable".into());
                }
                missing.insert(if reasons.is_empty() {
                    format!("{host}:{target}")
                } else {
                    format!("{host}:{target} ({})", reasons.join("; "))
                });
            }
        }
        missing.into_iter().collect()
    }
}
