//! Filter the original ready projection against one committed graph and spec observation.

use super::definitions::qualified;
use super::{
    callback, kw_method, lookup, prepare_before, refuse, resolve, Bound, MethodDef, Object, Policy,
    Python, Raw, Result, PREFLIGHT_BUDGET,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

static GROUPS: MethodDef = kw_method(c"native_spec_ready_groups", groups);
static TEXT: MethodDef = kw_method(c"native_spec_ready_text", text);

pub(super) const HOOKS: [(&str, &MethodDef); 2] =
    [("_ready_groups", &GROUPS), ("_ready_text", &TEXT)];

/// Apply the limit to eligible rows after filtering the original full ranking.
unsafe extern "C" fn groups(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let py = call.py;
        let store = call.get("self")?;
        let limit = call.get("n")?;
        let none = py.module("builtins")?.attr("None")?;
        call.put("n", &none)?;
        let project: Option<String> = call.get("project")?.decode_json()?;
        let owner: Option<String> = call.get("owner")?.decode_json()?;
        let candidates: Vec<Value> = store.method("_all_items", &[])?.decode_json()?;
        let mut keys: BTreeSet<_> = candidates
            .iter()
            .filter(|row| {
                row["state"] == "open"
                    && project
                        .as_ref()
                        .is_none_or(|name| row["project"] == name.as_str())
                    && owner
                        .as_ref()
                        .is_none_or(|name| row["owner"] == name.as_str())
            })
            .filter_map(lane_key)
            .map(str::to_owned)
            .collect();
        let deadline = Instant::now() + PREFLIGHT_BUDGET;
        let mut retried = false;
        let (prepared, base, items) = loop {
            let prepared = prepare_before(py, &store, &keys, deadline)?;
            let Some(base) = call.forward()? else {
                return Ok(None);
            };
            let items: Vec<Value> = lookup(py, &base, "items")?.decode_json()?;
            let missing: Vec<_> = items
                .iter()
                .filter_map(lane_key)
                .filter(|key| !prepared.policies.contains_key(*key))
                .collect();
            if missing.is_empty() || Instant::now() >= deadline {
                break (prepared, base, items);
            }
            // A writer can expose more lanes while preflight has released the lock.
            // Re-rank after covering them so the edges and aliases match the ranked view.
            if retried {
                return refuse(
                    py,
                    "conflict",
                    "ready candidates changed during spec preflight; retry ready",
                );
            }
            keys.extend(missing.into_iter().map(str::to_owned));
            retried = true;
        };
        let graph: Vec<Value> = store.method("_all_items", &[])?.decode_json()?;
        let states = graph
            .iter()
            .filter_map(|row| Some((row["key"].as_str()?, row["state"].as_str()?)))
            .collect::<BTreeMap<_, _>>();
        let moved = prepared.moved_projects();
        let mut blocked = Vec::new();
        let mut notices = Vec::new();
        let mut eligible = Vec::new();
        for row in items {
            let reasons = if let Some(key) = lane_key(&row) {
                let mut policy = prepared.policy(key, row["design_ref"].as_str());
                if moved.contains(row["project"].as_str().unwrap_or_default()) {
                    policy = match policy {
                        Policy::Verified(_) | Policy::Unverified => Policy::Unverified,
                        _ => Policy::Unavailable,
                    };
                }
                if let Some(code) = notice(&policy) {
                    notices.push(json!({"key":key, "code":code}));
                }
                reasons(py, &store, &row, key, policy, &states)?
            } else {
                Vec::new()
            };
            if reasons.is_empty() {
                eligible.push(row);
            } else {
                blocked.push(json!({"key": row["key"], "reasons": reasons}));
            }
        }
        blocked.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        notices.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        if limit.value != none.value {
            let builtins = py.module("builtins")?;
            let limit = builtins.method("int", &[&limit])?;
            let limit = builtins.method("max", &[&py.int(0)?, &limit])?;
            let bound = py.json(&eligible.len())?;
            let limit = builtins.method("min", &[&limit, &bound])?;
            eligible.truncate(limit.decode_json::<usize>()?);
        }
        for (key, rows) in [
            ("items", eligible),
            ("spec_blocked", blocked),
            ("spec_notices", notices),
        ] {
            base.method("__setitem__", &[&py.text(key)?, &py.json(&rows)?])?;
        }
        Ok(Some(base))
    })
}

/// Preserve the existing text formatter and add details from that same ready projection.
unsafe extern "C" fn text(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let store = call.get("self")?;
        let args = [
            call.get("project")?,
            call.get("n")?,
            call.get("owner")?,
            call.get("agent")?,
        ];
        let Some(projection) = store
            .attr("_ready_groups")?
            .call_preserving_error(&[&args[0], &args[1], &args[2], &args[3]], || Ok(()))?
        else {
            return Ok(None);
        };
        render_text(&call, &store, &projection).map(Some)
    })
}

/// Format all original groups and then append each safe blocker with its key.
fn render_text<'py>(
    call: &Bound<'py>,
    store: &Object<'py>,
    projection: &Object<'py>,
) -> Result<Object<'py>> {
    use std::fmt::Write as _;
    let py = call.py;
    let items = lookup(py, projection, "items")?;
    let graph = store.method("_all_items", &[])?;
    let unblocks = py
        .module("plangraph.views")?
        .method("unblocks", &[&graph])?;
    let yes = py.module("builtins")?.attr("True")?;
    let mut kw = vec![("unblocks", unblocks), ("server_items", yes)];
    for name in [
        "needs_reconcile",
        "in_progress",
        "unknown",
        "warnings",
        "merged_count",
    ] {
        kw.push((name, lookup(py, projection, name)?));
    }
    let kwargs = kw
        .iter()
        .map(|(key, value)| (*key, value))
        .collect::<Vec<_>>();
    let original = py
        .module("plangraph.keeper.fmt")?
        .attr("ready_text")?
        .call(&[&items], &kwargs)?;
    let blocked: Vec<Value> = lookup(py, projection, "spec_blocked")?.decode_json()?;
    let notices: Vec<Value> = lookup(py, projection, "spec_notices")?.decode_json()?;
    if blocked.is_empty() && notices.is_empty() {
        return Ok(original);
    }
    let mut text = py.decode(&original)?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for entry in blocked {
        for reason in entry["reasons"].as_array().into_iter().flatten() {
            let key = entry["key"].as_str().unwrap_or_default();
            let code = reason["code"].as_str().unwrap_or_default();
            write!(text, "Spec blocked {key}: {code}").unwrap();
            for field in ["prerequisite", "state", "id"] {
                if let Some(detail) = reason[field].as_str() {
                    write!(text, " {detail}").unwrap();
                }
            }
            text.push('\n');
        }
    }
    for entry in notices {
        let key = entry["key"].as_str().unwrap_or_default();
        let code = entry["code"].as_str().unwrap_or_default();
        writeln!(text, "Spec notice {key}: {code}").unwrap();
    }
    py.text(&text)
}

/// Keep other Keeper kinds outside the spec dispatch policy.
fn lane_key(row: &Value) -> Option<&str> {
    row["key"].as_str().filter(|_| row["kind"] == "lane")
}

/// Report compatibility and temporary read issues without changing eligibility.
fn notice(policy: &Policy) -> Option<&'static str> {
    match policy {
        Policy::Legacy => Some("legacy_classification_needed"),
        Policy::Unavailable => Some("spec_preflight_unavailable"),
        _ => None,
    }
}

/// Test every prerequisite against committed edges and canonical done state.
fn reasons<'py>(
    py: &'py Python,
    store: &Object<'py>,
    row: &Value,
    key: &str,
    policy: Policy,
    states: &BTreeMap<&str, &str>,
) -> Result<Vec<Value>> {
    let req = match policy {
        Policy::Absent | Policy::Legacy | Policy::Unavailable => return Ok(Vec::new()),
        Policy::Unverified => return Ok(vec![json!({"code": "unverified_packet"})]),
        Policy::Verified(req) => req,
    };
    let canonical = |raw: &str| resolve(py, store, raw);
    let edges = qualified(
        py,
        store,
        row["project"].as_str().unwrap_or_default(),
        row["depends_on"].as_array().map_or(&[][..], Vec::as_slice),
    )?;
    let required = req
        .items
        .iter()
        .map(|raw| canonical(raw))
        .collect::<Result<BTreeSet<_>>>()?;
    let mut reasons = Vec::new();
    for dep in required {
        let state = states.get(dep.as_str()).copied().unwrap_or("unknown");
        if !edges.contains(&dep) {
            reasons.push(json!({"code": "missing_edge", "prerequisite": dep, "state": state}));
        }
        if dep == key || state != "done" {
            reasons
                .push(json!({"code": "unmet_prerequisite", "prerequisite": dep, "state": state}));
        }
    }
    reasons.extend(
        req.questions
            .iter()
            .map(|id| json!({"code": "open_question", "id": id})),
    );
    if req.held {
        reasons.push(json!({"code": "held_at_dispatch"}));
    }
    Ok(reasons)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::check_ready_races;
