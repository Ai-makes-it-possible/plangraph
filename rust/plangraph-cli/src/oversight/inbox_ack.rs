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

    let ack_local = |opening: Opening| {
        store.edit(|inbox| {
            let row = inbox
                .finding(id)
                .ok_or("finding not found on the emitter")?;
            if !local.answers_to(&row.host) {
                return Err("the stored finding belongs to a different emitter".into());
            }
            if Opening::from(row) != opening {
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
        let opening = flags
            .get("--opening")
            .and_then(|value| Opening::parse(value))
            .ok_or("a pinned acknowledgement needs a valid --opening")?;
        return ack_local(opening);
    }
    let explicit_opening = flags
        .get("--opening")
        .map(|value| {
            requested.ok_or("--opening requires --host")?;
            Opening::parse(value).ok_or("invalid --opening")
        })
        .transpose()?;

    let inbox = store.read()?;
    let stored = inbox.finding(id);
    if requested.is_some_and(|name| local.answers_to(name)) {
        let opening = explicit_opening
            .or_else(|| stored.map(Opening::from))
            .ok_or("finding not found on the emitter")?;
        return ack_local(opening);
    }
    let copy = stored.filter(|row| row.to.iter().any(|to| to == role));
    let implicit = copy.filter(|_| requested.is_none());
    let own = implicit
        .filter(|row| local.answers_to(&row.host))
        .map(Opening::from);
    let mut targets = match (targets(), own) {
        (Ok(targets), _) => targets,
        (Err(_), Some(opening)) => return ack_local(opening),
        (Err(error), None) => return Err(error),
    };
    let inspected = inspection::read(store, role);
    if let Some(row) = implicit {
        let cached = cached_target(store, role, id, &targets, |_| true)?;
        if cached.is_some_and(|entry| !entry.target.answers_to(&row.host))
            || targets.iter().any(|target| {
                !target.answers_to(&row.host)
                    && inspected.iter().any(|entry| entry.matches(target, id))
            })
        {
            return Err("finding ID appears on more than one emitter; select --host".into());
        }
    }
    if let Some(opening) = own {
        return ack_local(opening);
    }
    if let Some(name) = requested.or_else(|| implicit.map(|row| row.host.as_str())) {
        targets.retain(|target| target.answers_to(name));
        if targets.len() != 1 {
            return Err("the finding's emitter is not uniquely registered".into());
        }
    }
    let expected = copy.filter(|row| {
        targets
            .first()
            .is_some_and(|target| target.answers_to(&row.host))
    });
    let same_cause = |row: &Finding| {
        expected.is_none_or(|local| row.check == local.check && row.key == local.key)
    };
    let observed = |target: &Target| {
        inspected
            .iter()
            .find(|entry| entry.matches(target, id) && entry.same_cause(expected))
            .map(|entry| entry.opening)
    };
    if requested.is_none()
        && targets
            .iter()
            .filter(|target| observed(target).is_some())
            .take(2)
            .count()
            > 1
    {
        return Err("finding ID appears on more than one emitter; select --host".into());
    }
    let inspect_first = "no inspected opening for this emitter; refresh the fleet inbox or supply --host and --opening";
    if explicit_opening.is_none() && !targets.iter().any(|target| observed(target).is_some()) {
        return Err(inspect_first.into());
    }
    let selected = match cached_target(store, role, id, &targets, same_cause)? {
        Some(entry) => Some(entry),
        None => fresh_target(&targets, role, id, same_cause, fetch)?,
    };
    let selected = selected.ok_or("could not verify the finding on its remote emitter")?;
    // Discovery verifies the emitter. A completed listing can replace the local mirror's selection.
    let opening = explicit_opening
        .or_else(|| observed(selected.target))
        .ok_or(inspect_first)?;
    send(selected.target, role, id, opening, flags)?;
    Ok(opening)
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
