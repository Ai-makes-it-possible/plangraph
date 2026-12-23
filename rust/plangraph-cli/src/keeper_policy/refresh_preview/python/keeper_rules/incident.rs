//! An incident on a done item opens a linked regression item, or extends the open one. The
//! done item is never changed. The link is the `corrects` column; `regression_of` is its name
//! for items of the series `<ID>-REGRESSION-<n>`.
use super::super::batch::{invoke, method};
use super::super::delivery::refused;
use super::super::spec_prerequisites::{callback, item, kw_method, resolve, without_preflight};
use super::{MethodDef, Object, Python, Raw, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;

static INCIDENT: MethodDef = kw_method(c"native_incident", incident);
static SHOW: MethodDef = kw_method(c"native_incident_show", show);
static APPEND: MethodDef = method(c"native_regression_write", write);
pub(super) const HOOKS: [(&str, &MethodDef); 2] = [("incident", &INCIDENT), ("_show", &SHOW)];

const DONE_CRITERIA: &str =
    "A test reproduces the incident and fails without the fix, and the fix is merged.";

/// Leave a refusal of the Store pending for the caller.
macro_rules! keeper {
    ($call:expr) => {
        match $call? {
            Some(value) => value,
            None => return Ok(None),
        }
    };
}

/// The number of `key` in the regression series of `source`.
fn suffix(key: &str, source: &str) -> Option<u32> {
    let id = source.split_once(':')?.1;
    let number = key.split_once(':')?.1.strip_prefix(id)?;
    number.strip_prefix("-REGRESSION-")?.parse().ok()
}

fn over(row: &Value) -> bool {
    matches!(row["state"].as_str(), Some("done" | "cancelled"))
}

/// Live, cancelled and unknown items keep the Store's own answer.
unsafe extern "C" fn incident(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let py = call.py;
        let store = call.get("self")?;
        let key = call.get("key")?;
        let builtins = py.module("builtins")?;
        if !builtins
            .method("isinstance", &[&key, &builtins.attr("str")?])?
            .truth()?
        {
            return call.forward();
        }
        let source = resolve(py, &store, &py.decode(&key)?)?;
        if item(py, &store, &source)?["state"] != "done" {
            return call.forward();
        }
        let principal = call.get("principal")?;
        let source = py.text(&source)?;
        let request = py.arguments(&[
            &store,
            &principal,
            &source,
            &call.get("text")?,
            &call.get("evidence")?,
        ])?;
        let write = py.scoped_callable(&APPEND, &request)?;
        let verb = py.text("incident")?;
        store
            .attr("_run")?
            .call_preserving_error(&[&principal, &verb, &source, &write], || Ok(()))
    })
}

/// The role, text and link checks of an incident on a live item, in its order.
fn report<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    source: &Object<'py>,
    text: &Object<'py>,
    evidence: &Object<'py>,
) -> Result<Option<Value>> {
    keeper!(store.attr("_require_role")?.call_preserving_error(
        &[principal, &py.text("l1")?, &py.text("router")?],
        || Ok(())
    ));
    let checked = py.module("plangraph.keeper.store_cards")?.attr("_text")?;
    let yes = py.module("builtins")?.attr("True")?;
    let text = keeper!(checked.call_with_keywords_preserving(
        &[&py.text("text")?, text],
        &[("required", &yes), ("key", source)],
    ));
    let cap = py.json(&json!(2048))?;
    let link = keeper!(checked.call_with_keywords_preserving(
        &[&py.text("evidence")?, evidence],
        &[("cap", &cap), ("key", source)],
    ));
    let mut payload = json!({"text": py.decode(&text)?});
    if let Some(link) = link.decode_json::<Option<String>>()? {
        let parts = py
            .module("urllib.parse")?
            .attr("urlsplit")?
            .call_preserving_error(&[&py.text(&link)?], || Ok(()))?;
        let web = match parts {
            Some(parts) => {
                let scheme: String = py.decode(&parts.attr("scheme")?)?;
                matches!(scheme.as_str(), "http" | "https") && parts.attr("hostname")?.truth()?
            }
            None => {
                py.clear_exception();
                false
            }
        };
        if !web || link.chars().any(char::is_whitespace) {
            refused(py, "validation", "evidence must be an HTTP(S) URL")?;
            return Ok(None);
        }
        payload["evidence"] = json!(link);
    }
    Ok(Some(payload))
}

/// Run one write transaction: the child, its link and the report commit together or not at all.
unsafe extern "C" fn write(request: Raw, args: Raw) -> Raw {
    invoke(request, args, |py, request, args| {
        let store = request.tuple_at(0)?;
        let principal = request.tuple_at(1)?;
        let source = request.tuple_at(2)?;
        let now = args.tuple_at(0)?;
        let Some(payload) = report(
            py,
            &store,
            &principal,
            &source,
            &request.tuple_at(3)?,
            &request.tuple_at(4)?,
        )?
        else {
            return Ok(None);
        };
        let exit = py.module("contextlib")?.attr("ExitStack")?.call(&[], &[])?;
        let manager = store.method("_write", &[])?;
        keeper!(exit
            .attr("enter_context")?
            .call_preserving_error(&[&manager], || Ok(())));
        let builtins = py.module("builtins")?;
        let none = builtins.attr("None")?;
        let abort = builtins.attr("RuntimeError")?;
        let fallback = py.arguments(&[&abort, &abort.call(&[], &[])?, &none])?;
        let source = py.decode(&source)?;
        let outcome = without_preflight(|| record(py, &store, &principal, &source, payload, &now));
        // Inside a batch the Store's own write blocks join this transaction.
        store.set("_batch", &none)?;
        let exit = exit.attr("__exit__")?;
        match outcome {
            Ok(Some(reply)) => {
                keeper!(exit.call_preserving_error(&[&none, &none, &none], || Ok(())));
                Ok(Some(reply))
            }
            Ok(None) => py.unwind_error(&exit, &fallback),
            Err(error) => {
                py.rollback(&exit, &fallback);
                Err(error)
            }
        }
    })
}

/// The open item of the series, or a new one, takes the report.
fn record<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    source: &str,
    payload: Value,
    now: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let batch = py
        .module("plangraph.keeper.store_ops")?
        .attr("OpBatch")?
        .call(&[], &[])?;
    store.set("_batch", &batch)?;
    let row = item(py, store, source)?;
    if row["state"] != "done" {
        let reason = format!("{source} changed while the incident was filed; send it again");
        refused(py, "conflict", &reason)?;
        return Ok(None);
    }
    let project = row["project"].as_str().unwrap_or_default();
    keeper!(store
        .attr("_may_manage")?
        .call_preserving_error(&[principal, &py.text(project)?], || Ok(())));
    let before = store.method("_all_items", &[])?;
    let graph: Vec<Value> = before.decode_json()?;
    let series: Vec<(u32, &Value)> = graph
        .iter()
        .filter(|other| other["corrects"] == source)
        .filter_map(|other| Some((suffix(other["key"].as_str()?, source)?, other)))
        .collect();
    let open = series
        .iter()
        .filter(|(_, other)| !over(other))
        .max_by_key(|(number, _)| *number);
    let (child, created) = match open {
        Some((_, open)) => (open["key"].as_str().unwrap_or_default().to_owned(), false),
        None => {
            let mut number = series.iter().map(|(number, _)| *number).max().unwrap_or(0);
            let child = loop {
                number += 1;
                let id = row["id"].as_str().unwrap_or_default();
                let child = format!("{project}:{id}-REGRESSION-{number}");
                if resolve(py, store, &child)? == child && item(py, store, &child)?.is_null() {
                    break child;
                }
            };
            (child, true)
        }
    };
    if created {
        let definition = child_row(py, store, principal, &child, &row, &graph, &payload)?;
        let rows = py.json(&json!([definition]))?;
        let legacy = py.module("builtins")?.attr("False")?;
        keeper!(store
            .attr("_create")?
            .call_preserving_error(&[principal, &rows, now, &legacy], || Ok(())));
    }
    let kind = py.text("incident_appended")?;
    let target = py.text(&child)?;
    keeper!(store.attr("_append")?.call_preserving_error(
        &[principal, &target, &kind, &py.json(&payload)?, now],
        || Ok(()),
    ));
    let at = store.method("_iso", &[now])?;
    let update = py.text("UPDATE items SET updated_at=? WHERE key=?")?;
    let values = py.arguments(&[&at, &target])?;
    store.attr("conn")?.method("execute", &[&update, &values])?;
    store.set("_batch", &py.module("builtins")?.attr("None")?)?;
    let ops = py.json(&json!([{"op":"create", "key":child}]))?;
    keeper!(store
        .attr("_final_validation")?
        .call_preserving_error(&[&before, &ops, &batch], || Ok(())));
    let mut reply = payload;
    reply["key"] = json!(child);
    reply["regression_of"] = json!(source);
    reply["at"] = json!(py.decode(&at)?);
    reply["author"] = json!(py.decode(&principal.attr("name")?)?);
    store
        .attr("_finish_retryable_write")?
        .call_preserving_error(&[principal, &py.json(&reply)?], || Ok(()))
}

/// The create row of a new regression item: the spec and the place in the plan of the source.
fn child_row<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    child: &str,
    source: &Value,
    graph: &[Value],
    payload: &Value,
) -> Result<Value> {
    let key = source["key"].as_str().unwrap_or_default();
    let project = source["project"].as_str().unwrap_or_default();
    let title = format!("Regression: {}", source["title"].as_str().unwrap_or(key));
    let description = format!(
        "How: Reproduce the incident of {key} and fix its cause with a test.\nWhy: {}",
        payload["text"].as_str().unwrap_or_default()
    );
    let mut row = json!({
        "project": project,
        "id": child.split_once(':').map_or(child, |parts| parts.1),
        "title": title.chars().take(200).collect::<String>(),
        "description": description.chars().take(2000).collect::<String>(),
        "done_criteria": DONE_CRITERIA,
        "corrects": key,
    });
    if source["design_ref"].is_string() {
        row["design_ref"] = source["design_ref"].clone();
    }
    if source["review_tier"] == "high" {
        row["review_tier"] = json!("high");
    }
    let any_project = py.decode(&principal.attr("role")?)? == "router";
    if let Some(gate) = parent_gate(graph, key, project, any_project) {
        row["under"] = json!(gate);
    }
    if let Some(parent) = slice_parent(py, store, principal, key)? {
        row["slice_parent"] = json!(parent);
    }
    Ok(row)
}

/// The nearest open gate or goal that waits for `source`, else the first open goal of its
/// project: an item must lead to a goal.
fn parent_gate(graph: &[Value], source: &str, project: &str, any_project: bool) -> Option<String> {
    let open = |row: &&Value| {
        !over(row)
            && matches!(row["kind"].as_str(), Some("gate" | "goal"))
            && (any_project || row["project"] == project)
    };
    let rank = |row: &&Value| {
        (
            row["project"] != project,
            -row["priority"].as_i64().unwrap_or(0),
            row["key"].as_str().unwrap_or_default().to_owned(),
        )
    };
    let mut seen = BTreeSet::from([source.to_owned()]);
    let mut level = seen.clone();
    while !level.is_empty() {
        let waiting: Vec<&Value> = graph
            .iter()
            .filter(|row| {
                row["depends_on"].as_array().is_some_and(|deps| {
                    deps.iter()
                        .any(|dep| dep.as_str().is_some_and(|dep| level.contains(dep)))
                })
            })
            .collect();
        if let Some(gate) = waiting.iter().copied().filter(open).min_by_key(rank) {
            return gate["key"].as_str().map(str::to_owned);
        }
        level = waiting
            .iter()
            .filter_map(|row| row["key"].as_str())
            .filter(|key| seen.insert((*key).to_owned()))
            .map(str::to_owned)
            .collect();
    }
    graph
        .iter()
        .filter(open)
        .filter(|row| row["kind"] == "goal" && row["project"] == project)
        .min_by_key(rank)
        .and_then(|row| row["key"].as_str())
        .map(str::to_owned)
}

/// The slice parent of the source, when the Store still accepts it for a new slice.
fn slice_parent<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    source: &str,
) -> Result<Option<String>> {
    let select = py.text("SELECT payload FROM events WHERE key=? AND type='item_created'")?;
    let rows = store
        .attr("conn")?
        .method("execute", &[&select, &py.json(&json!([source]))?])?
        .method("fetchone", &[])?;
    if !rows.truth()? {
        return Ok(None);
    }
    let payload = py.decode(&rows.method("__getitem__", &[&py.text("payload")?])?)?;
    let created: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
    let Some(parent) = created["slice_parent"].as_str() else {
        return Ok(None);
    };
    if store
        .attr("_check_slice_parent")?
        .call_preserving_error(&[principal, &py.text(parent)?], || Ok(()))?
        .is_none()
    {
        py.clear_exception();
        return Ok(None);
    }
    Ok(Some(parent.to_owned()))
}

/// Name the link of a regression item for the reader.
unsafe extern "C" fn show(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let Some(info) = call.forward()? else {
            return Ok(None);
        };
        let py = call.py;
        let of = |name: &str| -> Result<Option<String>> {
            info.method("get", &[&py.text(name)?])?.decode_json()
        };
        if let (Some(key), Some(source)) = (of("key")?, of("corrects")?) {
            if suffix(&key, &source).is_some() {
                info.method(
                    "__setitem__",
                    &[&py.text("regression_of")?, &py.text(&source)?],
                )?;
            }
        }
        Ok(Some(info))
    })
}
