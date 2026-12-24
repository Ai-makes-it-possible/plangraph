//! An incident on a done item opens a linked regression item, or extends the open one. The
//! done item is never changed. The link is the `corrects` column; `regression_of` is its name
//! for items of the series `<ID>-REGRESSION-<n>`.
use super::super::batch::{invoke, method};
use super::super::delivery::refused;
use super::super::spec_prerequisites::{
    callback, item, kw_method, observed_spec, preflighted, resolve, verify_definitions,
};
use super::{MethodDef, Object, Python, Raw, Result};
use crate::spec::prerequisite_git::Policy;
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
fn suffix(key: &str, source: &str) -> Option<u64> {
    let id = source.split_once(':')?.1;
    let number = key.split_once(':')?.1.strip_prefix(id)?;
    let digits = number.strip_prefix("-REGRESSION-")?;
    let plain = !digits.starts_with('0') && digits.bytes().all(|byte| byte.is_ascii_digit());
    digits
        .parse()
        .ok()
        .filter(|number| plain && *number <= u64::from(u32::MAX))
}

fn over(row: &Value) -> bool {
    matches!(row["state"].as_str(), Some("done" | "cancelled"))
}

/// The item that takes the next report on `source`.
enum Child {
    /// The open item of the series, with its project.
    Open { key: String, project: String },
    /// The first free number of the series.
    New(String),
}

fn next_child<'py>(
    py: &'py Python,
    store: &Object<'py>,
    source: &Value,
    graph: &[Value],
) -> Result<Child> {
    let key = source["key"].as_str().unwrap_or_default();
    let series: Vec<(u64, &Value)> = graph
        .iter()
        .filter(|other| other["corrects"] == key)
        .filter_map(|other| Some((suffix(other["key"].as_str()?, key)?, other)))
        .collect();
    let open = series
        .iter()
        .filter(|(_, other)| !over(other))
        .max_by_key(|(number, _)| *number);
    if let Some((_, open)) = open {
        let text = |name: &str| open[name].as_str().unwrap_or_default().to_owned();
        return Ok(Child::Open {
            key: text("key"),
            project: text("project"),
        });
    }
    let mut number = series.iter().map(|(number, _)| *number).max().unwrap_or(0);
    let project = source["project"].as_str().unwrap_or_default();
    let id = source["id"].as_str().unwrap_or_default();
    loop {
        number += 1;
        let child = format!("{project}:{id}-REGRESSION-{number}");
        if resolve(py, store, &child)? == child && item(py, store, &child)?.is_null() {
            return Ok(Child::New(child));
        }
    }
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
        let row = item(py, &store, &source)?;
        if row["state"] != "done" {
            return call.forward();
        }
        let graph: Vec<Value> = store.raising("_all_items", &[])?.decode_json()?;
        let keys = match next_child(py, &store, &row, &graph)? {
            Child::New(child) => BTreeSet::from([child]),
            Child::Open { .. } => BTreeSet::new(),
        };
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
        preflighted(py, &store, &keys, || {
            store
                .attr("_run")?
                .call_preserving_error(&[&principal, &verb, &source, &write], || Ok(()))
        })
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
        let close = exit.attr("__exit__")?;
        let outcome = match record(py, &store, &principal, &source, payload, &now) {
            // The transaction ends with the Store's own exception, as for a refusal.
            Err(_) if py.pending() => Ok(None),
            outcome => outcome,
        };
        // Inside a batch the Store's own write blocks join this transaction.
        let reset = || store.set("_batch", &none);
        match outcome {
            Ok(Some(reply)) => {
                reset()?;
                keeper!(close.call_preserving_error(&[&none, &none, &none], || Ok(())));
                Ok(Some(reply))
            }
            Ok(None) => {
                // A lookup made while a refusal waits may drop it, so it is set aside.
                py.preserve_error(reset)?;
                py.unwind_error(&close, &fallback)
            }
            Err(error) => {
                reset()?;
                py.rollback(&close, &fallback);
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
    let before = store.raising("_all_items", &[])?;
    let graph: Vec<Value> = before.decode_json()?;
    let at = store.method("_iso", &[now])?;
    let touch = |key: &Object<'py>| -> Result<()> {
        let update = py.text("UPDATE items SET updated_at=? WHERE key=?")?;
        let values = py.arguments(&[&at, key])?;
        store
            .attr("conn")?
            .raising("execute", &[&update, &values])?;
        Ok(())
    };
    let child = match next_child(py, store, &row, &graph)? {
        Child::Open { key, project } => {
            // A rehomed regression item belongs to the project it moved to.
            keeper!(store
                .attr("_may_manage")?
                .call_preserving_error(&[principal, &py.text(&project)?], || Ok(())));
            key
        }
        Child::New(child) => {
            let Some(packet) = observed_spec(&child) else {
                let reason =
                    format!("{source} changed while the incident was filed; send it again");
                refused(py, "conflict", &reason)?;
                return Ok(None);
            };
            let mut definition = child_row(py, store, principal, &child, &row, &graph, &payload)?;
            // Readiness sets aside the prerequisites of a packet the item does not link to.
            match packet {
                Policy::Absent => {} // No packet of its own: the link of the source stays.
                // An unverified set may be another project's in a shared repository.
                Policy::Unavailable | Policy::Unverified => definition["design_ref"] = Value::Null,
                _ => {
                    let id = child.split_once(':').map_or("", |parts| parts.1);
                    definition["design_ref"] = json!(format!("docs/specs/{id}.md"));
                }
            }
            let rows = py.json(&json!([definition]))?;
            let legacy = py.module("builtins")?.attr("False")?;
            keeper!(store
                .attr("_create")?
                .call_preserving_error(&[principal, &rows, now, &legacy], || Ok(())));
            keeper!(verify_definitions(py, store));
            child
        }
    };
    let kind = py.text("incident_appended")?;
    let target = py.text(&child)?;
    keeper!(store.attr("_append")?.call_preserving_error(
        &[principal, &target, &kind, &py.json(&payload)?, now],
        || Ok(()),
    ));
    touch(&target)?;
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
    py.json(&reply).map(Some)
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
    let how = format!("How: Reproduce the incident of {key} and fix its cause with a test.\nWhy:");
    let description = format!("{how} {}", payload["text"].as_str().unwrap_or_default());
    let mut row = json!({
        "project": project,
        "id": child.split_once(':').map_or(child, |parts| parts.1),
        "title": title.chars().take(200).collect::<String>(),
        "description": description.chars().take(2000).collect::<String>(),
        "done_criteria": DONE_CRITERIA,
        "corrects": key,
    });
    // A report may say which model reviewed what; a definition must not name one.
    let named = py.module("plangraph.keeper.store_tiers")?.method(
        "named_review_models",
        &[&py.json(&json!({"description": row["description"]}))?],
    )?;
    if py.module("builtins")?.method("list", &[&named])?.truth()? {
        row["description"] = json!(format!(
            "{how} the incident of {key}; its text is in this item's incidents."
        ));
    }
    if source["design_ref"].is_string() {
        row["design_ref"] = source["design_ref"].clone();
    }
    if source["review_tier"] == "high" {
        row["review_tier"] = json!("high");
    }
    if let Some(parent) = slice_parent(py, store, principal, key)? {
        row["slice_parent"] = json!(parent);
    }
    let any_project = py.decode(&principal.attr("role")?)? == "router";
    // A finished gate takes no new edge, so without an open one the Store refuses the item.
    if let Some(gate) = parent_gate(graph, key, project, any_project) {
        row["under"] = gate["key"].clone();
    }
    Ok(row)
}

/// The nearest open gate or goal that waits for `source`, else the first open goal of its
/// project: an item must lead to a goal.
fn parent_gate<'graph>(
    graph: &'graph [Value],
    source: &str,
    project: &str,
    any_project: bool,
) -> Option<&'graph Value> {
    let fits = |row: &&Value| {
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
        if let Some(gate) = waiting.iter().copied().filter(fits).min_by_key(rank) {
            return Some(gate);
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
        .filter(fits)
        .filter(|row| row["kind"] == "goal" && row["project"] == project)
        .min_by_key(rank)
}

/// The slice parent of the source, when the Store still accepts it for a new slice.
fn slice_parent<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    source: &str,
) -> Result<Option<String>> {
    // A rehomed item keeps its creation event under an old key.
    let select = py.text(
        "WITH RECURSIVE lineage(key) AS ( SELECT key FROM items WHERE key=? UNION \
         SELECT a.old_key FROM aliases a JOIN lineage l ON a.new_key=l.key) \
         SELECT e.payload FROM events e JOIN lineage l ON e.key=l.key \
         WHERE e.type='item_created'",
    )?;
    let rows = store
        .attr("conn")?
        .raising("execute", &[&select, &py.json(&json!([source]))?])?;
    let column = py.text("payload")?;
    // A rehome writes a creation event of its own, which records no parent.
    let parent = loop {
        let row = rows.raising("fetchone", &[])?;
        if !row.truth()? {
            return Ok(None);
        }
        let payload = py.decode(&row.method("__getitem__", &[&column])?)?;
        let created: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
        if let Some(parent) = created["slice_parent"].as_str() {
            break parent.to_owned();
        }
    };
    let parent = resolve(py, store, &parent)?;
    let refusal = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    if store
        .attr("_check_slice_parent")?
        .call_preserving_error(&[principal, &py.text(&parent)?], || Ok(()))?
        .is_none()
    {
        if !py.clear_if(&refusal) {
            return Err("the slice parent check raised".into());
        }
        return Ok(None);
    }
    Ok(Some(parent))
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
