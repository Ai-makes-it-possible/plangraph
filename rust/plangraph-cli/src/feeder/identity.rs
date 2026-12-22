//! What one tick knows from the site file and the host registry. Each is read once, here, and
//! every reader of either gets this value (docs/site-config.md#feeder-live-grant).
use super::{canonical_host, sources, Env, Policy};
use crate::site::config::{expand, Feeder, SiteConfig};
use pg_worker_core::hosts::HostRegistry;
use serde_json::Value;
use std::{fs, path::Path};

#[derive(Default)]
pub(crate) struct Identity {
    /// The `[feeder]` table; unset when the site file cannot be used.
    setting: Feeder,
    /// The registry the site file points at; empty when there is no usable file.
    registry: Value,
    /// Its ids and aliases, the only names that can grant.
    names: Policy,
    /// Why a registry file that is there cannot be used.
    problem: Option<String>,
    /// The same text, validated: the grant and the shared placement require it.
    validated: Option<HostRegistry>,
}

/// This host as the tick knows it.
pub(super) struct Local {
    /// The id of its registry entry, else the name it was given.
    pub(super) name: String,
    /// Whether its entry lets it run writers.
    pub(super) writes: bool,
}

/// The site setting as it applies to this host, without the kill switch.
pub(crate) struct Grant<'a> {
    pub(crate) decision: &'a str,
    host: String,
    names: &'a Policy,
}

impl Grant<'_> {
    /// Whether a host name is the granted host's id or one of its registry aliases.
    pub(crate) fn covers(&self, name: &str) -> bool {
        canonical_host(name, self.names) == self.host
    }
}

impl Identity {
    /// Read the site file, then the registry it names.
    pub(crate) fn load(home: &Path) -> Self {
        let site = SiteConfig::load(home).unwrap_or_default();
        let path = expand(home, &site.paths.hosts);
        let mut identity = Self {
            setting: site.feeder,
            ..Self::default()
        };
        match fs::read_to_string(&path) {
            Ok(text) => {
                identity.validated = HostRegistry::from_json_str(&text).ok();
                match parse(&text) {
                    Ok((registry, names)) => {
                        identity.registry = registry;
                        identity.names = names;
                    }
                    Err(problem) => identity.problem = Some(problem.into()),
                }
            }
            Err(_) if !path.exists() => {}
            Err(_) => identity.problem = Some("JSON file unreadable".into()),
        }
        identity
    }

    /// Add the registry's names to the tick's policy; explicit policy aliases stay.
    pub(super) fn add_names(&self, policy: &mut Policy) -> Result<(), String> {
        if let Some(problem) = &self.problem {
            return Err(problem.clone());
        }
        for (alias, id) in &self.names.host_aliases {
            policy
                .host_aliases
                .entry(alias.clone())
                .or_insert_with(|| id.clone());
        }
        Ok(())
    }

    /// The override, else the registry's `self`, known by its registry entry when listed.
    pub(super) fn local(&self, env: &Env, policy: &Policy) -> Option<Local> {
        let own = || {
            self.registry["self"]
                .as_str()
                .filter(|host| !host.trim().is_empty())
        };
        let given = sources::host_override(env).or_else(own)?;
        let entry = self.entry(given, policy);
        Some(Local {
            name: entry
                .and_then(|host| host["id"].as_str())
                .unwrap_or(given)
                .into(),
            writes: entry
                .and_then(|host| host["roles"].as_array())
                .is_none_or(|roles| roles.iter().any(|role| role == "implement")),
        })
    }

    /// The registry entry of a name: its registry id, else a policy alias of one, else the first
    /// DNS label of a fully qualified name.
    fn entry(&self, name: &str, policy: &Policy) -> Option<&Value> {
        let hosts = self.registry["hosts"].as_array()?;
        let find = |id: &str| {
            hosts.iter().find(|host| {
                host["id"]
                    .as_str()
                    .is_some_and(|own| own.eq_ignore_ascii_case(id))
            })
        };
        let renamed = canonical_host(name, policy);
        find(&canonical_host(name, &self.names))
            .or_else(|| find(&renamed))
            .or_else(|| find(renamed.split('.').next()?))
    }

    /// The grant when the site file names this host, else the failed condition.
    pub(crate) fn grant(&self, env: &Env) -> Result<Grant<'_>, &'static str> {
        let host = self.setting.live_host.as_deref().filter(|n| one_name(n));
        let decision = self.setting.live_decision.as_deref();
        let decision = decision.filter(|id| decision_id(id));
        let (Some(host), Some(decision)) = (host, decision) else {
            return Err("no_setting");
        };
        let registry = self.validated.as_ref().ok_or("not_named_host")?;
        let grant = Grant {
            decision,
            host: canonical_host(host, &self.names),
            names: &self.names,
        };
        let named = grant.covers(&registry.self_host)
            && sources::host_override(env).is_none_or(|name| grant.covers(name));
        named.then_some(grant).ok_or("not_named_host")
    }

    /// Judge a launching public tick: the decision id, or every failed condition.
    pub(super) fn permit(&self, env: &Env, held: bool) -> Result<String, Vec<&'static str>> {
        match self.grant(env) {
            Ok(grant) if !held => Ok(grant.decision.into()),
            granted => Err(granted
                .err()
                .into_iter()
                .chain(held.then_some("switch_present"))
                .collect()),
        }
    }

    /// The registry the shared placement ranks.
    pub(super) fn validated(&self) -> Option<&HostRegistry> {
        self.validated.as_ref()
    }
}

/// Decode the registry fields the tick reads and the names they give.
fn parse(text: &str) -> Result<(Value, Policy), &'static str> {
    let registry: Value = serde_json::from_str(text).map_err(|_| "invalid JSON file")?;
    let mut names = Policy::default();
    for host in registry["hosts"]
        .as_array()
        .ok_or("invalid host registry")?
    {
        let id = host["id"]
            .as_str()
            .ok_or("invalid registry host id")?
            .to_ascii_lowercase();
        names.host_aliases.entry(id.clone()).or_insert(id.clone());
        for alias in host["aliases"].as_array().into_iter().flatten() {
            let alias = alias.as_str().ok_or("invalid registry alias")?;
            names
                .host_aliases
                .entry(alias.to_ascii_lowercase())
                .or_insert(id.clone());
        }
    }
    Ok((registry, names))
}

/// One host name; wildcards and joined lists are not names.
fn one_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The form `D-NNNN`.
fn decision_id(id: &str) -> bool {
    id.strip_prefix("D-")
        .is_some_and(|number| number.len() == 4 && number.bytes().all(|b| b.is_ascii_digit()))
}
