//! Interpret a feeder launch receipt and bind it to its original roster.
use serde_json::Value;
use std::{collections::BTreeSet, fmt, io};

/// A complete refusal authorizes release of the attempt's claims and keeps its typed reason.
#[derive(Debug)]
pub struct DefinitiveRefusal {
    outcome: &'static str,
    reason: String,
}

impl fmt::Display for DefinitiveRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("spawner rejected or ended the run")
    }
}

impl std::error::Error for DefinitiveRefusal {}

/// Whether the receipt authorizes the feeder to release the attempt's claims.
pub fn definitive(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<DefinitiveRefusal>())
}

/// No writer was asked for: the dispatch request never left this host, or a hold stopped the
/// spawn. The reserved start is given back.
#[derive(Debug)]
pub struct NotSent(pub String);

impl fmt::Display for NotSent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotSent {}

/// The Keeper's refusal of a dispatch, which stands even when no record holds it.
#[derive(Debug)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// Whether the Keeper answered the dispatch with a refusal, so no cutoff reads it as a timeout.
pub fn refused_dispatch(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Refused>())
}

/// How a launch that provably started no writer counts against the item's start budget.
pub fn outcome(error: &io::Error) -> (&'static str, String) {
    if let Some(unsent) = error.get_ref().and_then(|e| e.downcast_ref::<NotSent>()) {
        return ("capacity", super::budget::redacted(&unsent.0));
    }
    let refusal = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<DefinitiveRefusal>());
    match refusal {
        Some(refusal) => (refusal.outcome, refusal.reason.clone()),
        // The tick ran out of time on a busy host before the spawner was asked.
        None if error.kind() == io::ErrorKind::TimedOut => ("capacity", "tick_deadline".into()),
        None => ("failure", super::budget::redacted(&error.to_string())),
    }
}

/// A durable admission can have a nonzero exit code. The receipt controls ownership.
pub fn parse_launch(raw: &[u8], exit: Option<i32>) -> io::Result<Value> {
    let run: Value = serde_json::from_slice(raw)
        .map_err(|_| io::Error::other("spawner failed without a JSON run receipt"))?;
    let has_id = run["run_id"].as_str().is_some_and(|id| !id.is_empty());
    if admitted(&run) {
        return Ok(run);
    }

    if has_id && proven_end(&run) {
        let (outcome, reason) = super::budget::classify(&run);
        return Err(io::Error::other(DefinitiveRefusal { outcome, reason }));
    }

    Err(io::Error::other(format!(
        "spawner failed without an admitted run receipt (exit {exit:?})"
    )))
}

/// Whether the record proves its run ended with nothing left running.
pub fn proven_end(run: &Value) -> bool {
    // A native writer can publish terminal status before its end record. A refusal is an
    // admission result and may already be definitive without an end time.
    (run["status"] == "refused" || run["ended"].is_number())
        && run["reason"] != "kill_incomplete"
        && run["error"] != "refusal_record_unreadable"
        && continuation(run) == Ok(None)
        && crate::run_finished(run).unwrap_or_default()
}

/// The run a record hands its work to; `Err` when a link is present but names no single run.
pub(super) fn continuation(run: &Value) -> Result<Option<&str>, ()> {
    let mut next = None;
    for link in [&run["child_run_id"], &run["continuation_run_id"]] {
        match link {
            Value::Null => {}
            Value::String(id) if id.is_empty() => {}
            Value::String(id) if next.is_none_or(|seen| seen == id) => next = Some(id.as_str()),
            _ => return Err(()),
        }
    }
    Ok(next)
}

/// The items a card or run record names: its batch, or else its single item.
pub fn roster<'a>(keys: &'a Value, lead: &'a Value) -> Option<BTreeSet<&'a str>> {
    let lead = lead.as_str()?;
    let members: BTreeSet<&str> = match keys {
        Value::Null => BTreeSet::from([lead]),
        Value::Array(keys) => keys.iter().map(Value::as_str).collect::<Option<_>>()?,
        _ => return None,
    };
    members.contains(lead).then_some(members)
}

/// Whether the record is a run of one launch: an implement run that still names every launched
/// item and carries the launch's status path or, on a record without one, its admitted run ID.
/// A scope addition may have added items since the launch.
pub fn bound(
    run: &Value,
    members: &BTreeSet<&str>,
    status: Option<&str>,
    run_id: Option<&str>,
) -> bool {
    let field = |name: &'static str| match &run[name] {
        Value::Null => &run["card"][name],
        value => value,
    };
    run["role"] == "implement"
        && roster(field("item_keys"), field("item_key"))
            .is_some_and(|keys| members.is_subset(&keys))
        && match field("writer_status_path") {
            Value::Null => run_id.is_some() && run["run_id"].as_str() == run_id,
            path => status.is_some() && path.as_str() == status,
        }
}

/// Whether the spawner identifies a run that owns or has used its admission.
pub fn admitted(run: &Value) -> bool {
    run["run_id"].as_str().is_some_and(|id| !id.is_empty())
        && matches!(
            run["status"].as_str(),
            Some("queued" | "unknown" | "planned" | "running" | "completed" | "succeeded")
        )
}
