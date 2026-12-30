//! Route acknowledgements only to the registered emitter of the selected finding.
use super::collect::{self, Target};
use super::config::valid_id;
use super::finding::Finding;
use super::inbox::{read_json, Store};
use std::collections::BTreeMap;

pub(super) fn acknowledge(
    store: &Store,
    (local, now): (&Target, i64),
    id: &str,
    flags: &BTreeMap<&str, &str>,
    targets: impl FnOnce() -> Result<Vec<Target>, String>,
    fetch: impl FnMut(&Target, &str) -> Result<String, String>,
    send: impl FnOnce(&Target, &str, &str, &BTreeMap<&str, &str>) -> Result<(), String>,
) -> Result<(), String> {
    let role = flags.get("--role").copied().unwrap_or("overseer");
    let requested = flags.get("--host").copied();
    if !valid_id(id) || !valid_id(role) || requested.is_some_and(|name| !valid_id(name)) {
        return Err("invalid inbox role, host or finding identifier".into());
    }

    let ack_local = || {
        store.edit(|inbox| {
            let row = inbox
                .finding(id)
                .ok_or("finding not found on the emitter")?;
            if !local.answers_to(&row.host) {
                return Err("the stored finding belongs to a different emitter".into());
            }
            inbox.ack(
                id,
                role,
                now,
                flags.get("--item").copied(),
                flags.get("--lesson").copied(),
                flags.get("--fix").copied(),
            )
        })
    };
    if requested.is_some_and(|name| local.answers_to(name)) {
        return ack_local();
    }
    if flags.contains_key("--local-only") {
        return Err("the requested emitter is not this host".into());
    }

    let inbox = store.read()?;
    let copy = inbox
        .finding(id)
        .filter(|row| row.to.iter().any(|to| to == role));
    let own = requested.is_none() && copy.is_some_and(|row| local.answers_to(&row.host));
    let mut targets = match targets() {
        Ok(targets) => targets,
        Err(_) if own => return ack_local(),
        Err(error) => return Err(error),
    };
    let ambiguous = || "finding ID appears on more than one emitter; select --host".to_owned();
    let expected = copy.filter(|_| requested.is_none());
    if let Some(row) = expected {
        let cached = cached_target(store, role, id, &targets, |_| true)?;
        if cached.is_some_and(|target| !target.answers_to(&row.host)) {
            return Err(ambiguous());
        }
    }
    if own {
        return ack_local();
    }
    if let Some(name) = requested.or_else(|| expected.map(|row| row.host.as_str())) {
        targets.retain(|target| target.answers_to(name));
        if targets.len() != 1 {
            return Err("the finding's emitter is not uniquely registered".into());
        }
    }
    let same_cause = |row: &Finding| {
        expected.is_none_or(|local| row.check == local.check && row.key == local.key)
    };
    let target = match cached_target(store, role, id, &targets, same_cause)? {
        Some(target) => Some(target),
        None => fresh_target(&targets, role, id, same_cause, fetch)?,
    };
    let target = target.ok_or("could not verify the finding on its remote emitter")?;
    send(target, role, id, flags)
}
/// Locate a remote finding using readable caches, then verify live reports on a cache miss.
pub(super) fn cached_target<'a>(
    store: &Store,
    role: &str,
    id: &str,
    targets: &'a [Target],
    matches: impl Fn(&Finding) -> bool,
) -> Result<Option<&'a Target>, String> {
    if !valid_id(id) || !valid_id(role) {
        return Err("invalid inbox role or finding identifier".into());
    }
    let mut matched = None;
    for target in targets {
        if !valid_id(&target.id) {
            return Err("invalid inventory host label".into());
        }
        let path = target.cache_path(store, role);
        let cached: Option<Vec<Finding>> = read_json(&path).unwrap_or_default();
        if cached.is_some_and(|rows| {
            rows.iter().any(|row| {
                row.schema == 1
                    && row.id == id
                    && row.to.iter().any(|to| to == role)
                    && target.answers_to(&row.host)
                    && matches(row)
            })
        }) {
            if matched.is_some() {
                return Err("finding ID appears in more than one remote inbox".into());
            }
            matched = Some(target);
        }
    }
    Ok(matched)
}

/// Find the owner of a displayed finding even if a previous cache publication failed.
pub(super) fn fresh_target<'a>(
    targets: &'a [Target],
    role: &str,
    id: &str,
    matches: impl Fn(&Finding) -> bool,
    mut fetch: impl FnMut(&Target, &str) -> Result<String, String>,
) -> Result<Option<&'a Target>, String> {
    if !valid_id(id) || !valid_id(role) {
        return Err("invalid inbox role or finding identifier".into());
    }
    let mut matched = None;
    for target in targets {
        if let Ok(report) =
            fetch(target, role).and_then(|text| collect::parse_remote(&text, target, role))
        {
            if report
                .findings
                .iter()
                .any(|row| row.id == id && target.answers_to(&row.host) && matches(row))
                && matched.replace(target).is_some()
            {
                return Err("finding ID appears in more than one remote inbox".into());
            }
        }
    }
    Ok(matched)
}
