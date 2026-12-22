//! What one tick knows from the site file and the host registry. Each is read once, here, and
//! every reader of either gets this value (docs/site-config.md#feeder-live-grant).
use super::{canonical_host, names::listed, sources, Env, Policy};
use crate::site::config::{expand, Feeder, SiteConfig};
use pg_worker_core::hosts::HostRegistry;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::{fs, path::Path};

#[derive(Default)]
pub(crate) struct Identity {
    /// The `[feeder]` table; unset when the site file cannot be used.
    setting: Feeder,
    /// The registry the site file points at; empty when there is no usable file.
    registry: Value,
    /// Its ids and aliases, each mapped to its id as written.
    names: BTreeMap<String, String>,
    /// Why a registry file that is there cannot be used.
    problem: Option<String>,
    /// The same text, validated: the grant and the shared placement require it.
    validated: Option<HostRegistry>,
}

/// This host as the tick knows it.
pub(super) struct Local {
    /// The override, else the registry's `self`, as written.
    pub(super) name: String,
    /// Whether its registry entry lets it run writers.
    pub(super) writes: bool,
}

/// The site setting as it applies to this host, without the kill switch.
pub(crate) struct Grant<'a> {
    pub(crate) decision: &'a str,
    id: &'a str,
    names: &'a BTreeMap<String, String>,
}

impl Grant<'_> {
    /// Whether a host name resolves to the granted host's registry id.
    pub(crate) fn covers(&self, name: &str) -> bool {
        listed(self.names, name).is_some_and(|id| id == self.id)
    }
}

impl Identity {
    /// Read the site file, then the registry it names. With `grant_only` the caller wants nothing
    /// but the grant, so an absent or malformed one opens no registry.
    pub(crate) fn load(home: &Path, grant_only: bool) -> Self {
        let site = SiteConfig::load(home).unwrap_or_default();
        let mut identity = Self {
            setting: site.feeder,
            ..Self::default()
        };
        if grant_only && identity.setting().is_none() {
            return identity;
        }
        let path = expand(home, &site.paths.hosts);
        match regular_text(&path) {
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

    /// The well-formed `[feeder]` pair: one host name and a decision.
    fn setting(&self) -> Option<(&str, &str)> {
        let host = self.setting.live_host.as_deref();
        let decision = self.setting.live_decision.as_deref();
        Some((
            host.filter(|name| one_name(name))?,
            decision.filter(|id| decision_id(id))?,
        ))
    }

    /// Give the tick's policy the registry's names, apart from its own aliases.
    pub(super) fn add_names(&self, policy: &mut Policy) -> Result<(), String> {
        if let Some(problem) = &self.problem {
            return Err(problem.clone());
        }
        policy.registry_names.clone_from(&self.names);
        Ok(())
    }

    /// The override, else the registry's `self`, with what its registry entry allows.
    pub(super) fn local(&self, env: &Env, policy: &Policy) -> Option<Local> {
        let own = || {
            self.registry["self"]
                .as_str()
                .filter(|host| !host.trim().is_empty())
        };
        let name = sources::host_override(env).or_else(own)?;
        // A name the registry does not list may be a policy alias of a listed host.
        let id = listed(&self.names, name)
            .or_else(|| listed(&self.names, &canonical_host(name, policy)));
        let entry = id.and_then(|id| {
            let mut hosts = self.registry["hosts"].as_array()?.iter();
            hosts.find(|host| host["id"].as_str() == Some(id))
        });
        Some(Local {
            name: name.into(),
            writes: entry
                .and_then(|host| host["roles"].as_array())
                .is_none_or(|roles| roles.iter().any(|role| role == "implement")),
        })
    }

    /// The grant when the site file names this host, else the failed condition.
    pub(crate) fn grant(&self, env: &Env) -> Result<Grant<'_>, &'static str> {
        let (host, decision) = self.setting().ok_or("no_setting")?;
        let registry = self.validated.as_ref().ok_or("not_named_host")?;
        let grant = Grant {
            decision,
            id: listed(&self.names, host).ok_or("not_named_host")?,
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

/// The registry's text. Only a regular file is read, so a pipe there cannot stall the caller.
fn regular_text(path: &Path) -> std::io::Result<String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

/// Decode the registry fields the tick reads and the names they give.
fn parse(text: &str) -> Result<(Value, BTreeMap<String, String>), &'static str> {
    let registry: Value = serde_json::from_str(text).map_err(|_| "invalid JSON file")?;
    let mut names = BTreeMap::new();
    for host in registry["hosts"]
        .as_array()
        .ok_or("invalid host registry")?
    {
        let id = host["id"].as_str().ok_or("invalid registry host id")?;
        names.entry(id.to_owned()).or_insert_with(|| id.to_owned());
        for alias in host["aliases"].as_array().into_iter().flatten() {
            let alias = alias.as_str().ok_or("invalid registry alias")?;
            names
                .entry(alias.to_owned())
                .or_insert_with(|| id.to_owned());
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
