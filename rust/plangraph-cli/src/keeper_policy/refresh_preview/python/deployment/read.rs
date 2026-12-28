//! Shape additive response fields for legacy-compatible Keeper reads.
use super::super::{
    batch::{invoke, method},
    Object, Python, Raw, Result,
};
use super::{get, installed, put, put_counts, readiness::ReadyScope, select, LATEST_FOR_ITEM};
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

/// Fields this projection adds to an item, in the order it adds them.
const ADDED: [&str; 3] = ["deployment", "effective_state", "depends_on_deployed"];

/// Let a field-filtered snapshot request the fields this projection adds.
pub(super) fn name_fields(py: &Python) -> Result<()> {
    let filter = py.module("plangraph.keeper.snapshot_filter")?;
    let added = py
        .module("builtins")?
        .method("tuple", &[&py.json(&ADDED)?])?;
    let fields = filter.attr("FIELDS")?.method("__add__", &[&added])?;
    filter.set("FIELDS", &fields)
}

/// Read current rows once for a snapshot.
fn projections<'py>(py: &'py Python, store: &Object<'py>) -> Result<BTreeMap<String, Projection>> {
    if !installed(py, store)? {
        return Ok(BTreeMap::new());
    }
    let sql = "SELECT COALESCE(jsonb_agg(to_jsonb(d)), '[]'::jsonb)::text FROM keeper_current_deployment d";
    let rows: Vec<Projection> = select(py, store, sql, &[])?;
    Ok(rows.into_iter().map(|row| (row.key.clone(), row)).collect())
}

/// Look up the selected close in the item's current epoch.
fn projection<'py>(
    py: &'py Python,
    store: &Object<'py>,
    row: &Object<'py>,
    key: &Object<'py>,
) -> Result<Option<Projection>> {
    if py.decode(&get(py, row, "state")?)? != "done" || !installed(py, store)? {
        return Ok(None);
    }
    select(
        py,
        store,
        &format!(
            "SELECT COALESCE((SELECT to_jsonb(d) FROM items i
             CROSS JOIN LATERAL ({LATEST_FOR_ITEM}) d
             WHERE i.key=? AND i.state='done'), 'null'::jsonb)::text"
        ),
        &[key],
    )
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
        if super::super::snapshot_cache::reads::project_show(&store, &row, &key)? {
            return Ok(Some(row));
        }
        let projection = projection(py, &store, &row, &key)?;
        let _ = project_row(py, &row, projection.as_ref())?;
        super::super::deployment_graph::show(py, &store, &row, &key)?;
        Ok(Some(row))
    })
}

/// Decorate only items already selected by Keeper's snapshot filters.
pub(super) unsafe extern "C" fn snapshot(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(snapshot) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let field = py.text("items")?;
        if !snapshot.method("__contains__", &[&field])?.truth()? {
            return Ok(Some(snapshot));
        }
        let items = get(py, &snapshot, "items")?;
        if !items.truth()? {
            put_counts(py, &snapshot, &BTreeMap::new())?;
            return Ok(Some(snapshot));
        }
        let store = args.tuple_at(0)?;
        let projections = projections(py, &store)?;
        let filter = snapshot.method("get", &[&py.text("filter")?])?;
        let projected = filter.truth()? && get(py, &filter, "fields")?.truth()?;
        let wanted: Vec<String> = if projected {
            get(py, &filter, "fields")?.decode_json()?
        } else {
            Vec::new()
        };
        let requirements = if projected && !wanted.iter().any(|name| name == ADDED[2]) {
            Default::default()
        } else {
            super::super::deployment_graph::requirements(py, &store, false, None)?
        };
        let selected_states: BTreeMap<String, String> = if projected {
            #[derive(Deserialize)]
            struct Key {
                key: String,
            }
            let keys: Vec<_> = items
                .decode_json::<Vec<Key>>()?
                .into_iter()
                .map(|row| row.key)
                .collect();
            select(
                py,
                &store,
                "SELECT COALESCE(jsonb_object_agg(key,state), '{}'::jsonb)::text
                 FROM items WHERE key IN (SELECT jsonb_array_elements_text(?::jsonb))",
                &[&py.text(&serde_json::to_string(&keys).map_err(|error| error.to_string())?)?],
            )?
        } else {
            BTreeMap::new()
        };
        let mut counts = BTreeMap::<_, usize>::new();
        let item_count = items.method("__len__", &[])?.decode_json::<i64>()?;
        for i in 0..item_count {
            let row = items.method("__getitem__", &[&py.int(i as _)?])?;
            let key = py.decode(&get(py, &row, "key")?)?;
            let projection = projections.get(&key);
            let state = if projected {
                let Some(state) = selected_states.get(&key) else {
                    continue;
                };
                let full = py.dict()?;
                put(py, &full, "state", &py.text(state)?)?;
                let state = project_row(py, &full, projection)?;
                super::super::deployment_graph::project(py, &full, requirements.get(&key))?;
                for name in ADDED {
                    if wanted.iter().any(|field| field == name)
                        && full.method("__contains__", &[&py.text(name)?])?.truth()?
                    {
                        put(py, &row, name, &get(py, &full, name)?)?;
                    }
                }
                state
            } else {
                let state = project_row(py, &row, projection)?;
                super::super::deployment_graph::project(py, &row, requirements.get(&key))?;
                state
            };
            *counts.entry(state).or_default() += 1;
        }
        put_counts(py, &snapshot, &counts)?;
        Ok(Some(snapshot))
    })
}

/// Expose the readiness rows and their completion counts using the same committed view.
pub(super) unsafe extern "C" fn ready_data(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        use super::super::snapshot_cache::reads;

        let store = args.tuple_at(0)?;
        let cached = reads::requirements(&store, false);
        let direct = cached.is_none().then(|| ReadyScope::enter(&store));
        let Some(reply) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let principal = args.tuple_at(1)?;
        let none = py.module("builtins")?.attr("None")?;
        let filter = |index, name| {
            if unsafe { (py.0.tuple_size)(args.value) } > index {
                return args.tuple_at(index);
            }
            if !kwargs.is_null() {
                let name = py.text(name)?;
                let value = unsafe { (py.0.dict_item)(kwargs, name.value) };
                if !value.is_null() {
                    unsafe { (py.0.incref)(value) };
                    return py.object(value, "ready filter");
                }
            }
            Ok(none.owned())
        };
        let project = filter(2, "project")?;
        let owner = filter(4, "owner")?;
        let projects = match py.decode(&principal.attr("role")?)?.as_str() {
            "l1" | "worker" | "reviewer" => {
                let projects: Option<Vec<String>> = principal.attr("projects")?.decode_json()?;
                Some(projects.unwrap_or_default())
            }
            _ => None,
        };
        let (requirements, counts) = if let Some(scope) = direct {
            let facts = scope.finish(py, &store)?;
            (
                facts.all,
                facts
                    .completed
                    .scoped(project.decode_json()?, owner.decode_json()?, projects),
            )
        } else {
            (
                cached.ok_or("missing cached deployment requirements")?,
                reads::completed(&store, &project, &owner, projects)?
                    .ok_or("missing cached deployment counts")?,
            )
        };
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
        let note = row.method("get", &[&py.text("note")?])?;
        let text = if note.truth()? {
            let note = py.decode(&note)?;
            let first = note.lines().next().unwrap_or_default();
            let length = note.chars().count();
            py.text(&format!(
                "{}\nnote ({length} chars): {first}\n",
                py.decode(&text)?.trim_end()
            ))?
        } else {
            text
        };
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
