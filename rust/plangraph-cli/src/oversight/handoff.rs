//! Oversight findings relevant to a session about to hand over.

use super::{checks::friction::ID, finding::Finding, inbox::Store, options, USAGE};
use serde_json::{json, Value};

pub(super) type Owner = (Option<String>, Option<String>);

/// Keep the source identity where the incident record supplies one.
pub(super) fn owner(row: &Value) -> Option<Owner> {
    let get = |key: &str| {
        row[key]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let owner = (get("session_id"), get("role"));
    (owner.0.is_some() || owner.1.is_some()).then_some(owner)
}

/// Preserve attribution for each source behind a grouped friction finding.
pub(super) fn owner_evidence(owners: impl IntoIterator<Item = Owner>) -> Vec<Value> {
    owners
        .into_iter()
        .map(|(session_id, role)| json!({"session_id": session_id, "role": role}))
        .collect()
}

/// Read the scoped handoff gate, or audit the entire inbox when called without a scope.
pub(super) fn check(store: &Store, args: &[String], now: i64) -> Result<(), String> {
    let flags = options(args, &["--session", "--role"], &[])?;
    let (session, role) = match (flags.get("--session"), flags.get("--role")) {
        (None, None) => (None, None),
        (Some(&session), Some(&role)) if !role.is_empty() => (Some(session), Some(role)),
        _ => return Err(USAGE.into()),
    };
    let inbox = store.read()?;
    let mut blocked = false;
    for row in inbox
        .list("overseer", now)
        .into_iter()
        .filter(|row| row.is_open())
    {
        let unacknowledged = row.check == ID && row.ack.is_none();
        let blind = row.probe.as_deref() == Some(ID) || row.check == "oversight.flood";
        if blind
            || unacknowledged
                && session
                    .zip(role)
                    .is_none_or(|(sid, role)| owns(row, sid, role))
        {
            println!("{} {}", row.id, row.summary);
            blocked = true;
        } else if unacknowledged {
            println!("WARNING {} {}", row.id, row.summary);
        }
    }
    if blocked {
        return Err("handoff blocked by unacknowledged friction or incomplete oversight".into());
    }
    Ok(())
}

/// A session attribution takes precedence over a role attribution on each incident.
fn owns(row: &Finding, sid: &str, role: &str) -> bool {
    let relevant = |owner: &Value| {
        owner["session_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map_or_else(|| owner["role"].as_str() == Some(role), |id| id == sid)
    };
    relevant(&row.evidence)
        || row.evidence["owners"]
            .as_array()
            .is_some_and(|owners| owners.iter().any(relevant))
}
