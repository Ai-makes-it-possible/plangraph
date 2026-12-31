//! Route acknowledgements only to the registered emitter and selected opening.
pub(super) mod inspection;
mod transport;

use super::collect::{self, Target};
use super::config::valid_id;
use super::finding::Finding;
use super::inbox::{read_json, Store};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

pub(super) use transport::remote_ack;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) struct Opening {
    reopened: u64,
    opened_at: i64,
}

impl From<&Finding> for Opening {
    fn from(row: &Finding) -> Self {
        Self {
            reopened: row.reopened,
            opened_at: row.opened_at,
        }
    }
}

impl fmt::Display for Opening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.reopened, self.opened_at)
    }
}

impl Opening {
    fn parse(value: &str) -> Option<Self> {
        let (reopened, opened_at) = value.split_once(':')?;
        Some(Self {
            reopened: reopened.parse().ok()?,
            opened_at: opened_at.parse().ok()?,
        })
    }

    pub(super) fn confirmation(self, id: &str) -> String {
        format!("ACK {id} opening={self}")
    }
}

pub(super) fn acknowledge(
    store: &Store,
    (local, now): (&Target, i64),
    id: &str,
    flags: &BTreeMap<&str, &str>,
    targets: impl FnOnce() -> Result<Vec<Target>, String>,
    fetch: impl FnMut(&Target, &str) -> Result<String, String>,
    send: impl FnOnce(&Target, &str, &str, Opening, &BTreeMap<&str, &str>) -> Result<(), String>,
) -> Result<Opening, String> {
    let role = flags.get("--role").copied().unwrap_or("overseer");
    let requested = flags.get("--host").copied();
    if !valid_id(id) || !valid_id(role) || requested.is_some_and(|name| !valid_id(name)) {
        return Err("invalid inbox role, host or finding identifier".into());
    }
    let explicit_opening = flags
        .get("--opening")
        .map(|value| {
            requested.ok_or("--opening requires --host")?;
            Opening::parse(value).ok_or("invalid --opening")
        })
        .transpose()?;

    let runner_host = super::runner::recorded_host(store);
    let owns_row = |row: &Finding| {
        stored_here(local, row)
            || runner_host
                .as_deref()
                .is_some_and(|host| pg_worker_core::hosts::same_name(host, &row.host))
    };
    let ack_local = || {
        store.edit(|inbox| {
            let row = inbox
                .finding(id)
                .ok_or("finding not found on the emitter")?;
            if !owns_row(row) {
                return Err("the stored finding belongs to a different emitter".into());
            }
            let opening = Opening::from(row);
            if explicit_opening.is_none() && opening.reopened != 0 {
                return Err("a reopened finding requires --host and --opening".into());
            }
            if explicit_opening.is_some_and(|expected| expected != opening) {
                return Err("the finding opening changed before acknowledgement".into());
            }
            inbox.ack(
                id,
                role,
                now,
                flags.get("--item").copied(),
                flags.get("--lesson").copied(),
                flags.get("--fix").copied(),
            )?;
            Ok(opening)
        })
    };
    if flags.contains_key("--local-only") {
        if !requested.is_some_and(|name| local.answers_to(name)) {
            return Err("the requested emitter is not this host".into());
        }
        explicit_opening.ok_or("a pinned acknowledgement needs a valid --opening")?;
        return ack_local();
    }
    if requested.is_some_and(|name| local.answers_to(name)) {
        return ack_local();
    }

    let inbox = store.read()?;
    let copy = inbox
        .finding(id)
        .filter(|row| row.to.iter().any(|to| to == role));
    let select = "a remote finding requires --host and --opening from the inbox listing";
    let Some(name) = requested else {
        if !copy.is_some_and(owns_row) {
            return Err(select.into());
        }
        let targets = targets().unwrap_or_default();
        let inspected = inspection::read(store, role);
        if cached_target(store, role, id, &targets, |_| true)?.is_some()
            || targets
                .iter()
                .any(|target| inspected.iter().any(|entry| entry.matches(target, id)))
        {
            return Err("finding ID appears on more than one emitter; select --host".into());
        }
        return ack_local();
    };
    let opening = explicit_opening.ok_or(select)?;
    let targets: Vec<_> = targets()?
        .into_iter()
        .filter(|target| target.answers_to(name))
        .collect();
    let [target] = targets.as_slice() else {
        return Err("the finding's emitter is not uniquely registered".into());
    };
    let expected = copy.filter(|row| !owns_row(row) && target.answers_to(&row.host));
    let same_cause = |row: &Finding| {
        expected.is_none_or(|local| row.check == local.check && row.key == local.key)
    };
    let selected = match cached_target(store, role, id, &targets, same_cause)? {
        Some(entry) => Some(entry),
        None => fresh_target(&targets, role, id, same_cause, fetch)?,
    };
    let selected = selected.ok_or("could not verify the finding on its remote emitter")?;
    send(selected.target, role, id, opening, flags)?;
    Ok(opening)
}

/// These checks write to the local inbox with the subject's label.
pub(super) fn stored_here(local: &Target, row: &Finding) -> bool {
    local.answers_to(&row.host)
        || row.check == "oversight.stale"
        || (row.check == "ci.test-timing" && row.host == "ci")
}

pub(super) struct Located<'a> {
    pub(super) target: &'a Target,
}

fn finding_on(
    target: &Target,
    role: &str,
    id: &str,
    rows: &[Finding],
    matches: &impl Fn(&Finding) -> bool,
) -> bool {
    rows.iter().any(|row| {
        row.schema == 1
            && row.id == id
            && row.to.iter().any(|to| to == role)
            && target.answers_to(&row.host)
            && matches(row)
    })
}

/// Locate the emitter using readable caches.
pub(super) fn cached_target<'a>(
    store: &Store,
    role: &str,
    id: &str,
    targets: &'a [Target],
    matches: impl Fn(&Finding) -> bool,
) -> Result<Option<Located<'a>>, String> {
    if !valid_id(id) || !valid_id(role) {
        return Err("invalid inbox role or finding identifier".into());
    }
    let mut matched = None;
    for target in targets {
        if !valid_id(&target.id) {
            return Err("invalid inventory host label".into());
        }
        let path = target.cache_path(store, role);
        let cached: Vec<Finding> = read_json(&path).unwrap_or_default().unwrap_or_default();
        if finding_on(target, role, id, &cached, &matches)
            && matched.replace(Located { target }).is_some()
        {
            return Err("finding ID appears in more than one remote inbox".into());
        }
    }
    Ok(matched)
}

/// Find the emitter even if a previous cache publication failed.
pub(super) fn fresh_target<'a>(
    targets: &'a [Target],
    role: &str,
    id: &str,
    matches: impl Fn(&Finding) -> bool,
    mut fetch: impl FnMut(&Target, &str) -> Result<String, String>,
) -> Result<Option<Located<'a>>, String> {
    if !valid_id(id) || !valid_id(role) {
        return Err("invalid inbox role or finding identifier".into());
    }
    let mut matched = None;
    for target in targets {
        if let Ok(report) =
            fetch(target, role).and_then(|text| collect::parse_remote(&text, target, role))
        {
            if finding_on(target, role, id, &report.findings, &matches)
                && matched.replace(Located { target }).is_some()
            {
                return Err("finding ID appears in more than one remote inbox".into());
            }
        }
    }
    Ok(matched)
}
