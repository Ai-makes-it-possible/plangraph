//! Decide which `host:unit` pairs a merged item still lacks a deployment proof for.
mod rows;
mod sources;

use super::HostScope;
use crate::deploy_manifest::stamp::GIT_LIMIT;
use crate::deploy_manifest::{on_roles, report, retired_unit, roles, Manifest, UnitEntry};
use crate::host_sync::release::receipt_health::{Run, UnitHealth};
use pg_worker_core::hosts::HostRegistry;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

const UNNAMED: &str = "(hosts unnamed)";

/// The item's landings the release holds, its installed binaries and its unit health.
type Receipt = (
    BTreeSet<String>,
    BTreeSet<String>,
    BTreeMap<String, UnitHealth>,
);

#[derive(Deserialize)]
pub(super) struct Request {
    targets: BTreeSet<String>,
    /// The item's landed changes, as paths or `[status, path]` pairs.
    changes: Vec<Value>,
    named: BTreeSet<String>,
    /// Hosts of an aggregate host-sync proof.
    release: BTreeSet<String>,
    /// Hosts each unit's own landed part declares.
    parts: BTreeMap<String, BTreeSet<String>>,
    /// Refs of the deploy rows the live check counts, and of the current release proof.
    rows: Vec<Value>,
    /// The commits a release must hold to have delivered the item.
    landings: BTreeSet<String>,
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
            .filter(|entry| entry.bin == name)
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

struct Gate {
    /// `(host id, unit)` pairs the rows prove.
    proven: BTreeSet<(String, String)>,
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
            // A target no role places is owed by the whole release roster.
            return if hosts.is_empty() {
                self.every_host()
            } else {
                hosts
            };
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

    /// `None` when the pair is proven, else why it is not, where that is known.
    fn gap(&self, host: &str, target: &str) -> Option<Vec<String>> {
        let id = self.id(host);
        let receipt = self
            .request
            .coverage
            .iter()
            .find(|(name, _)| self.id(name) == id)
            .and_then(|(_, receipt)| receipt.as_ref());
        let health = receipt.and_then(|(_, _, units)| units.get(target));
        // Failed is asked first: neither a release nor a deploy row outweighs it.
        if health.is_some_and(UnitHealth::off) {
            return None;
        }
        if !health.is_some_and(UnitHealth::failed) {
            let proven = self.proven.contains(&(id, target.to_owned()));
            let released = receipt.is_some_and(|(held, binaries, _)| {
                let landings = &self.request.landings;
                !landings.is_empty()
                    && landings.is_subset(held)
                    && match target.strip_prefix("bin:") {
                        Some(name) => binaries.contains(name),
                        None => health.is_some_and(|health| {
                            health.current == Some(true) && health.run == Run::Proven
                        }),
                    }
            });
            if proven || released {
                return None;
            }
        }
        Some(
            health
                .and_then(state_text)
                .map(str::to_owned)
                .into_iter()
                .collect(),
        )
    }
}

/// Why the unit's own reading does not prove it; `None` when the reading is sound.
fn state_text(health: &UnitHealth) -> Option<&'static str> {
    Some(match (health.failed(), health.run, health.current) {
        (true, ..) => "unit failed",
        (_, Run::Missing, _) => "unit missing",
        (_, _, None) | (_, Run::Unknown, _) => "unit health unknown",
        (_, _, Some(false)) => "unit stale",
        (_, Run::Inactive, _) => "unit inactive",
        (_, Run::TimerInactive, _) => "timer inactive",
        (_, Run::Running, _) => "first run in progress",
        (_, Run::Pending, _) => "no successful run since install",
        (_, Run::OldProcess, _) => "old process",
        (_, Run::Proven | Run::Off, _) => return None,
    })
}

/// Whether the manifest of main owes any of `targets` a proof; no target reads nothing.
pub(super) fn owes(
    targets: &[String],
    changes: &[Value],
    repo: Option<&Path>,
    head: &str,
    own_repo: bool,
    limit: Duration,
) -> io::Result<bool> {
    if targets.is_empty() {
        return Ok(false);
    }
    let repo = present(repo)?;
    let manifest = sources::manifest(repo, Some(head), limit)?;
    let programs = sources::programs(changes, repo, Some(head), limit)?;
    Ok(sources::built(targets, &programs)
        .iter()
        .any(|target| !matches!(place(manifest.as_ref(), target, own_repo), Place::Nowhere)))
}

/// The repository when something is at its path; only a path that is not there means none.
fn present(repo: Option<&Path>) -> io::Result<Option<&Path>> {
    let Some(path) = repo else {
        return Ok(None);
    };
    match std::fs::metadata(path) {
        Ok(_) => Ok(Some(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Request {
    /// The missing pairs, sorted, each with the reason a reader needs.
    pub(super) fn missing(mut self) -> io::Result<Vec<String>> {
        let configured = self.repo.as_deref();
        let repo = present(configured)?;
        // Without the checkout no Cargo.toml names a program, so a proof may be another program's.
        let unnamed = configured.is_some() && repo.is_none();
        let head = self.head.as_deref();
        let manifest = sources::manifest(repo, head, GIT_LIMIT)?;
        let programs = sources::programs(&self.changes, repo, head, GIT_LIMIT)?;
        let targets = sources::built(&self.targets, &programs);
        let parts = std::mem::take(&mut self.parts);
        let proven = rows::proven(&self.rows);
        let mut gate = Gate {
            proven: BTreeSet::new(),
            roster: Roster::load(),
            manifest,
            request: self,
        };
        gate.proven = proven
            .into_iter()
            .map(|(host, unit)| (gate.id(&host), unit))
            .collect();
        // A part declares hosts under its file, folder or file name; proofs carry the installed one.
        for (key, mut hosts) in parts {
            // A name several changed files go by ties its hosts to none of their programs.
            if sources::shared(&programs, &key) {
                hosts.extend(gate.every_host());
            }
            for name in sources::built([&key], &programs) {
                gate.request
                    .parts
                    .entry(name)
                    .or_default()
                    .extend(hosts.clone());
            }
        }
        let mut missing = BTreeSet::new();
        for target in &targets {
            let place = place(gate.manifest.as_ref(), target, gate.request.own_repo);
            if matches!(place, Place::Nowhere) {
                continue;
            }
            let hosts = gate.hosts(target, &place);
            if hosts.is_empty() {
                missing.insert(UNNAMED.to_owned());
            }
            for host in hosts {
                let mut reasons = match gate.gap(&host, target) {
                    Some(reasons) => reasons,
                    None if unnamed && target.starts_with("bin:") => {
                        vec!["program name unreadable".into()]
                    }
                    None => continue,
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
        Ok(missing.into_iter().collect())
    }
}
