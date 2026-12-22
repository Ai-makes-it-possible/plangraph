//! The owner's one-host grant for live feeder launches (docs/site-config.md#feeder-live-grant).
use super::{canonical_host, sources, Env, Policy};
use crate::site::config::SiteConfig;
use pg_worker_core::host_launch::feeder_off;
use std::path::Path;

/// The site setting as it applies to this host, without the kill switch.
pub(crate) struct Grant {
    pub(crate) decision: String,
    host: String,
    registry: Policy,
}

impl Grant {
    /// Whether a host name is the granted host or one of its registry aliases.
    pub(crate) fn covers(&self, name: &str) -> bool {
        canonical_host(name, &self.registry) == self.host
    }
}

/// Return the grant when the site file names this host, else the failed condition.
pub(crate) fn grant(home: &Path, env: &Env) -> Result<Grant, &'static str> {
    let setting = SiteConfig::load(home).map_err(|_| "no_setting")?.feeder;
    let host = setting.live_host.filter(|name| one_name(name));
    let decision = setting.live_decision.filter(|id| decision_id(id));
    let (Some(host), Some(decision)) = (host, decision) else {
        return Err("no_setting");
    };
    // Identity comes from the host registry alone, so no feeder policy alias can grant it.
    let mut registry = Policy::default();
    let local = sources::registry_policy(home, &mut registry)
        .ok()
        .flatten()
        .ok_or("not_named_host")?;
    let grant = Grant {
        host: canonical_host(&host, &registry),
        decision,
        registry,
    };
    let named =
        grant.covers(&local) && sources::host_override(env).is_none_or(|name| grant.covers(name));
    named.then_some(grant).ok_or("not_named_host")
}

/// Judge a launching public tick: the decision id, or every failed condition.
pub(super) fn permit(home: &Path, env: &Env) -> Result<String, Vec<&'static str>> {
    let held = feeder_off(home);
    match grant(home, env) {
        Ok(grant) if !held => Ok(grant.decision),
        granted => Err(granted
            .err()
            .into_iter()
            .chain(held.then_some("switch_present"))
            .collect()),
    }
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
