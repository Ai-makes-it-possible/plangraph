//! Filter the original ready projection against one committed graph and spec observation.

use super::definitions::qualified;
use super::{
    callback, kw_method, lookup, prepare_before, refuse, resolve, Bound, MethodDef, Object, Policy,
    Prepared, Python, Raw, Result, PREFLIGHT_BUDGET,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, time::Instant};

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
        let mut keys = candidate_keys(py, &store, project.as_deref(), owner.as_deref())?;
        let deadline = Instant::now() + PREFLIGHT_BUDGET;
        let mut retried = false;
        let mut prepared = Prepared::default();
        let (base, items) = loop {
            prepared
                .policies
                .append(&mut prepare_before(py, &store, &keys, deadline)?.policies);
            let Some(base) = call.forward()? else {
                return Ok(None);
            };
            let ranked = lookup(py, &base, "items")?;
            let items = ranked_items(py, &ranked, &none)?;
            let missing: Vec<_> = items
                .iter()
                .filter_map(|(_, key)| key.as_ref())
                .filter(|key| !prepared.policies.contains_key(*key))
                .collect();
            if missing.is_empty() || Instant::now() >= deadline {
                break (base, items);
            }
            // A writer can expose more lanes while preflight has released the lock.
            if retried {
                return refuse(
                    py,
                    "conflict",
                    "ready candidates changed during spec preflight; retry ready",
                );
            }
            // Extend the observation for new keys without rereading the first pass.
            keys = missing.into_iter().cloned().collect();
            retried = true;
        };
        let mut states = super::super::snapshot_cache::reads::ready_states(&store);
        let mut blocked = Vec::new();
        let mut notices = Vec::new();
        let eligible = py.module("builtins")?.method("list", &[])?;
        let append = eligible.attr("append")?;
        let mut eligible_count = 0;
        for (row, lane) in items {
            if let Some(key) = lane {
                let link = optional_text(py, &row, "design_ref", &none)?;
                let policy = prepared.policy(&key, link.as_deref());
                if let Some(code) = policy.notice() {
                    notices.push(json!({"key":key, "code":code}));
                }
                if let Policy::Verified(req) = policy {
                    let row_project = py.decode(&lookup(py, &row, "project")?)?;
                    let edges = if req.items.is_empty() {
                        Vec::new()
                    } else {
                        if states.is_none() {
                            states = Some(item_states(py, &store)?);
                        }
                        lookup(py, &row, "depends_on")?.decode_json()?
                    };
                    let reasons =
                        reasons(py, &store, &row_project, &edges, &key, req, states.as_ref())?;
                    if !reasons.is_empty() {
                        blocked.push(json!({"key":key, "reasons":reasons}));
                        continue;
                    }
                }
            }
            append.call(&[&row], &[])?;
            eligible_count += 1;
        }
        blocked.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        notices.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        let eligible = if limit.value == none.value {
            eligible
        } else {
            let builtins = py.module("builtins")?;
            let limit = builtins.method("int", &[&limit])?;
            let limit = builtins.method("max", &[&py.int(0)?, &limit])?;
            let bound = py.int(eligible_count)?;
            let limit = builtins.method("min", &[&limit, &bound])?;
            let slice = builtins.method("slice", &[&limit])?;
            eligible.method("__getitem__", &[&slice])?
        };
        base.method("__setitem__", &[&py.text("items")?, &eligible])?;
        for (key, rows) in [("spec_blocked", blocked), ("spec_notices", notices)] {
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

/// Discover open lane keys without loading the Store's full item and edge snapshot.
fn candidate_keys(
    py: &Python,
    store: &Object<'_>,
    project: Option<&str>,
    owner: Option<&str>,
) -> Result<BTreeSet<String>> {
    let mut query = String::from("SELECT key FROM items WHERE kind='lane' AND state='open'");
    let mut params = Vec::new();
    for (predicate, value) in [(" AND project=?", project), (" AND owner=?", owner)] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            query.push_str(predicate);
            params.push(py.text(value)?);
        }
    }
    let params = py.arguments(&params.iter().collect::<Vec<_>>())?;
    let rows = store
        .attr("conn")?
        .method("execute", &[&py.text(&query)?, &params])?;
    let get_key = py
        .module("operator")?
        .method("itemgetter", &[&py.int(0)?])?;
    collect_column(py, &rows, &get_key)
}

/// Load the direct path's state index only when a verified declaration needs it.
fn item_states<'py>(py: &'py Python, store: &Object<'py>) -> Result<Object<'py>> {
    let rows = store
        .attr("conn")?
        .method("execute", &[&py.text("SELECT key, state FROM items")?])?;
    let builtins = py.module("builtins")?;
    let pairs = builtins.method("map", &[&builtins.attr("tuple")?, &rows])?;
    builtins.method("dict", &[&pairs])
}

/// Decode a narrow projection of a DB cursor through its existing Python interface.
fn collect_column<T: serde::de::DeserializeOwned>(
    py: &Python,
    rows: &Object<'_>,
    project: &Object<'_>,
) -> Result<T> {
    let builtins = py.module("builtins")?;
    let mapped = builtins.method("map", &[project, rows])?;
    builtins.method("list", &[&mapped])?.decode_json()
}

/// Retain the ranked Python rows and decode only lane identities.
fn ranked_items<'py>(
    py: &'py Python,
    rows: &Object<'py>,
    none: &Object<'py>,
) -> Result<Vec<(Object<'py>, Option<String>)>> {
    let len = rows.method("__len__", &[])?.decode_json::<i64>()?;
    let get = rows.attr("__getitem__")?;
    let mut ranked = Vec::with_capacity(len as usize);
    for i in 0..len {
        let row = get.call(&[&py.int(i)?], &[])?;
        let key = if optional_text(py, &row, "kind", none)?.as_deref() == Some("lane") {
            Some(py.decode(&lookup(py, &row, "key")?)?)
        } else {
            None
        };
        ranked.push((row, key));
    }
    Ok(ranked)
}

/// Read an optional text field without converting the surrounding row.
fn optional_text(
    py: &Python,
    row: &Object<'_>,
    field: &str,
    none: &Object<'_>,
) -> Result<Option<String>> {
    let value = lookup(py, row, field)?;
    (value.value != none.value)
        .then(|| py.decode(&value))
        .transpose()
}

/// Test every prerequisite against committed edges and canonical done state.
fn reasons<'py>(
    py: &'py Python,
    store: &Object<'py>,
    project: &str,
    edges: &[Value],
    key: &str,
    req: crate::spec::prerequisites::Prerequisites,
    states: Option<&Object<'py>>,
) -> Result<Vec<Value>> {
    let canonical = |raw: &str| resolve(py, store, raw);
    let edges = qualified(py, store, project, edges)?;
    let required = req
        .items
        .iter()
        .map(|raw| canonical(raw))
        .collect::<Result<BTreeSet<_>>>()?;
    let mut reasons = Vec::new();
    for dep in required {
        let state: Option<String> = match states {
            Some(states) => lookup(py, states, &dep)?.decode_json()?,
            None => None,
        };
        let state = state.as_deref().unwrap_or("unknown");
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
