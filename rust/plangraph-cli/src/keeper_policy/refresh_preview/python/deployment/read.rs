//! Shape additive response fields for legacy-compatible Keeper reads.
use super::super::{
    batch::{invoke, method},
    Object, Python, Raw, Result,
};
use super::{get, installed, put, select};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Projection {
    key: String,
    disposition: String,
    landing: Value,
    duties: Value,
    reason: Option<String>,
    close_seq: i64,
}

/// Read current rows once for a snapshot, or one row for show.
fn projections<'py>(
    py: &'py Python,
    store: &Object<'py>,
    key: Option<&Object<'py>>,
) -> Result<BTreeMap<String, Projection>> {
    if !installed(py, store)? {
        return Ok(BTreeMap::new());
    }
    let sql = "SELECT COALESCE(jsonb_agg(to_jsonb(d)), '[]'::jsonb)::text FROM keeper_current_deployment d";
    let rows: Vec<Projection> = if let Some(key) = key {
        select(py, store, &format!("{sql} WHERE key=?"), &[key])?
    } else {
        select(py, store, sql, &[])?
    };
    Ok(rows.into_iter().map(|row| (row.key.clone(), row)).collect())
}

/// Add effective state and a versioned disposition while preserving the legacy state.
fn project_row(py: &Python, row: &Object<'_>, projection: Option<&Projection>) -> Result<String> {
    let state = py.decode(&get(py, row, "state")?)?;
    let mut effective = state.as_str();
    if state == "done" {
        let deployment = match projection {
            Some(entry) => {
                if entry.disposition == "deployed" {
                    effective = "deployed";
                }
                json!({"version":1,"disposition":entry.disposition,"landing":entry.landing,
                       "duties":entry.duties,"reason":entry.reason,"close_seq":entry.close_seq})
            }
            None => json!({"version":1,"disposition":"unknown","landing":[],"duties":[]}),
        };
        put(py, row, "deployment", &py.json(&deployment)?)?;
    }
    put(py, row, "effective_state", &py.text(effective)?)?;
    Ok(effective.to_owned())
}

/// Add deployment and required-edge fields to the existing show and brief responses.
pub(super) unsafe extern "C" fn show(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(row) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let key = args.tuple_at(1)?;
        let projections = projections(py, &store, Some(&key))?;
        let _ = project_row(py, &row, projections.get(&py.decode(&key)?))?;
        super::super::deployment_graph::show(py, &store, &row, &key)?;
        Ok(Some(row))
    })
}

/// Decorate only items already selected by Keeper's snapshot filters.
pub(super) unsafe extern "C" fn snapshot(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(snapshot) = original.forward_keywords(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let field = py.text("items")?;
        if !snapshot.method("__contains__", &[&field])?.truth()? {
            return Ok(Some(snapshot));
        }
        let items = get(py, &snapshot, "items")?;
        if !items.truth()? {
            put(
                py,
                &snapshot,
                "effective_counts",
                &py.json(&json!({
                    "states": {}, "done": 0, "deployed": 0, "completed": 0
                }))?,
            )?;
            return Ok(Some(snapshot));
        }
        let store = args.tuple_at(0)?;
        let projections = projections(py, &store, None)?;
        let requirements = super::super::deployment_graph::requirements(py, &store, false, None)?;
        let mut counts = BTreeMap::<_, usize>::new();
        let item_count = items.method("__len__", &[])?.decode_json::<i64>()?;
        for i in 0..item_count {
            let row = items.method("__getitem__", &[&py.int(i as _)?])?;
            let key = py.decode(&get(py, &row, "key")?)?;
            let fields = row.attr_or_none("get")?;
            if !fields.call(&[&py.text("state")?], &[])?.truth()? {
                continue;
            }
            let state = project_row(py, &row, projections.get(&key))?;
            super::super::deployment_graph::project(py, &row, requirements.get(&key))?;
            *counts.entry(state).or_default() += 1;
        }
        let done = counts.get("done").copied().unwrap_or(0);
        let deployed = counts.get("deployed").copied().unwrap_or(0);
        put(
            py,
            &snapshot,
            "effective_counts",
            &py.json(&json!({
                "states": counts, "done": done, "deployed": deployed, "completed": done + deployed
            }))?,
        )?;
        Ok(Some(snapshot))
    })
}

/// Expose the readiness rows and their completion counts using the same committed view.
pub(super) unsafe extern "C" fn ready_data(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_keywords(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let requirements = super::super::deployment_graph::requirements(py, &store, false, None)?;
        for group in ["items", "needs_reconcile", "in_progress", "unknown"] {
            let rows = get(py, &reply, group)?;
            for index in 0..rows.method("__len__", &[])?.decode_json::<i64>()? {
                let row = rows.method("__getitem__", &[&py.int(index as _)?])?;
                let key = py.decode(&get(py, &row, "key")?)?;
                put(py, &row, "effective_state", &get(py, &row, "state")?)?;
                if let Some(targets) = requirements.get(&key) {
                    super::super::deployment_graph::project(py, &row, Some(targets))?;
                }
            }
        }
        let counts: Value = if installed(py, &store)? {
            select(py, &store, "SELECT jsonb_build_object(
                'done', total-deployed, 'deployed', deployed, 'completed', total)::text
                FROM (SELECT count(*) total, count(*) FILTER (WHERE d.disposition='deployed') deployed
                FROM items i LEFT JOIN keeper_current_deployment d USING (key)
                WHERE i.state='done') counts", &[])?
        } else {
            select(
                py,
                &store,
                "SELECT jsonb_build_object(
                'done', count(*), 'deployed', 0, 'completed', count(*))::text
                FROM items WHERE state='done'",
                &[],
            )?
        };
        put(py, &reply, "effective_counts", &py.json(&counts)?)?;
        Ok(Some(reply))
    })
}

static SHOW_TEXT: super::super::MethodDef = method(c"native_deployment_show_text", show_text);

/// Add the human-facing disposition to the native item's existing text view.
pub(super) fn install_text(py: &Python) -> Result<()> {
    let fmt = py.module("plangraph.keeper.fmt")?;
    let callable = py.scoped_callable(&SHOW_TEXT, &fmt.attr("show_text")?)?;
    fmt.set("show_text", &callable)
}

/// Keep all existing show content and append completed deployment status.
unsafe extern "C" fn show_text(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(text) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let row = args.tuple_at(0)?;
        let deployment = row.method("get", &[&py.text("deployment")?])?;
        if !deployment.truth()? {
            return Ok(Some(text));
        }
        let status = py.decode(&get(py, &deployment, "disposition")?)?;
        let display = match status.as_str() {
            "deployed" => "deployed",
            "nothing_to_deploy" => "done, nothing to deploy",
            "pending" => "done, deployment pending",
            _ => "done, deploy unknown",
        };
        let text = py.decode(&text)?;
        Ok(Some(py.text(&format!(
            "{}
{}
",
            text.trim_end(),
            display
        ))?))
    })
}
