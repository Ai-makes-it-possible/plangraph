//! Preserve deployed edges in the native client's YAML and offline graph views.
use super::{get, invoke, keywords, method, put, requirements, Object, Python, Raw, Result, FIELD};
use crate::keeper_policy::refresh_preview::deployment_graph::{waiting_on_deploy, Requirements};
use serde_json::Value;
use std::collections::BTreeSet;

static IMPORT: super::super::MethodDef = method(c"native_yaml_import", import_record);
static EXPORT_ROWS: super::super::MethodDef = method(c"native_yaml_rows", export_rows);
static EXPORT: super::super::MethodDef = method(c"native_yaml_export", export_record);
static READY: super::super::MethodDef = keywords(c"native_local_ready", ready);
static BLOCKED: super::super::MethodDef = keywords(c"native_local_blocked", blocked);
static CRITICAL: super::super::MethodDef = keywords(c"native_local_critical", critical);

pub(in super::super) fn install(py: &Python, args: &[String]) -> Result<()> {
    if args
        .windows(2)
        .any(|pair| pair[0] == "admin" && matches!(pair[1].as_str(), "import" | "export"))
    {
        install_yaml(py)?;
    }
    let views = py.module("plangraph.views")?;
    for (name, adapter) in [
        ("ready", &READY),
        ("blocked", &BLOCKED),
        ("critical_path", &CRITICAL),
    ] {
        views.set(name, &py.scoped_callable(adapter, &views.attr(name)?)?)?;
    }
    Ok(())
}

fn install_yaml(py: &Python) -> Result<()> {
    let create = py
        .module("plangraph.keeper.store_create")?
        .attr("CreateMixin")?;
    py.bind_method(&create, "_normalise_create", &super::NORMALISE)?;
    py.bind_method(&create, "_insert_item", &super::INSERT)?;
    let importer = py.module("plangraph.keeper.importer")?;
    for (name, adapter) in [
        ("_normalise_item", &IMPORT),
        ("_read_items", &EXPORT_ROWS),
        ("_export_record", &EXPORT),
    ] {
        importer.set(name, &py.scoped_callable(adapter, &importer.attr(name)?)?)?;
    }
    Ok(())
}

unsafe extern "C" fn import_record(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let row = args.tuple_at(0)?;
        let builtins = py.module("builtins")?;
        if !builtins
            .method("isinstance", &[&row, &builtins.attr("dict")?])?
            .truth()?
            || !row.method("__contains__", &[&py.text(FIELD)?])?.truth()?
        {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let clean = row.method("copy", &[])?;
        let edges = clean.method("pop", &[&py.text(FIELD)?])?;
        let passed = py.arguments(&[&clean, &args.tuple_at(1)?])?;
        let Some(record) = original.forward_preserving_error(&passed, || Ok(()))? else {
            return Ok(None);
        };
        put(py, &record, FIELD, &edges)?;
        Ok(Some(record))
    })
}

unsafe extern "C" fn export_rows(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(rows) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let source = args.tuple_at(0)?;
        let store = if source.attr_or_none("conn")?.truth()? {
            source
        } else {
            py.module("types")?
                .attr("SimpleNamespace")?
                .call(&[], &[("conn", &source)])?
        };
        let mut required = requirements(py, &store, false, None)?;
        if required.is_empty() {
            return Ok(Some(rows));
        }
        for index in 0..rows.method("__len__", &[])?.decode_json::<i64>()? {
            let record = rows.method("__getitem__", &[&py.int(index as _)?])?;
            let key = py.decode(&get(py, &record, "key")?)?;
            if let Some(edges) = required.remove(&key) {
                put(py, &record, FIELD, &py.json(&edges)?)?;
            }
        }
        Ok(Some(rows))
    })
}

unsafe extern "C" fn export_record(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(record) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let edges = args.tuple_at(0)?.method("get", &[&py.text(FIELD)?])?;
        if edges.truth()? {
            put(py, &record, FIELD, &edges)?;
        }
        Ok(Some(record))
    })
}

fn unmet(items: &[Value]) -> Requirements {
    let deployed: BTreeSet<_> = items
        .iter()
        .filter(|row| row["effective_state"] == "deployed")
        .filter_map(|row| row["key"].as_str())
        .collect();
    let mut edges = Requirements::new();
    for row in items {
        let Some(source) = row["key"].as_str() else {
            continue;
        };
        for target in row[FIELD]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !deployed.contains(target) {
                edges
                    .entry(source.to_owned())
                    .or_default()
                    .insert(target.to_owned());
            }
        }
    }
    edges
}

unsafe extern "C" fn ready(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(rows) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let items: Vec<Value> = args.tuple_at(0)?.decode_json()?;
        let edges = unmet(&items);
        Ok(Some(filter_ready(py, rows, &edges)?))
    })
}

/// Remove candidates with an unmet deployment edge without changing their ordering.
pub(super) fn filter_ready<'py>(
    py: &'py Python,
    rows: Object<'py>,
    edges: &Requirements,
) -> Result<Object<'py>> {
    if edges.is_empty() {
        return Ok(rows);
    }
    let mut ready: Vec<Value> = rows.decode_json()?;
    ready.retain(|row| {
        !row["key"]
            .as_str()
            .is_some_and(|key| edges.contains_key(key))
    });
    py.json(&ready)
}

unsafe extern "C" fn blocked(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let items: Vec<Value> = args.tuple_at(0)?.decode_json()?;
        let edges = unmet(&items);
        if edges.is_empty() {
            return Ok(Some(reply));
        }
        let filter = if unsafe { (py.0.tuple_size)(args.value) } > 1 {
            args.tuple_at(1)?.decode_json::<Option<String>>()?
        } else if !kwargs.is_null() {
            let project = py.text("project")?;
            let value = unsafe { (py.0.dict_item)(kwargs, project.value) };
            if value.is_null() {
                None
            } else {
                unsafe { (py.0.incref)(value) };
                py.object(value, "local project filter")?.decode_json()?
            }
        } else {
            None
        };
        let mut blocked: Requirements = reply.decode_json()?;
        for row in &items {
            if !matches!(row["state"].as_str(), Some("open" | "claimed"))
                || filter
                    .as_deref()
                    .is_some_and(|project| row["project"].as_str() != Some(project))
            {
                continue;
            }
            if let Some(key) = row["key"].as_str() {
                if let Some(targets) = edges.get(key) {
                    blocked
                        .entry(key.to_owned())
                        .or_default()
                        .extend(targets.iter().cloned());
                }
            }
        }
        Ok(Some(py.json(&blocked)?))
    })
}

unsafe extern "C" fn critical(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let items: Vec<Value> = args.tuple_at(0)?.decode_json()?;
        let waiting = waiting_on_deploy(&items, &unmet(&items));
        if waiting.is_empty() {
            return original.forward_keywords_then(&args, kwargs, || Ok(()));
        }
        let actionable: Vec<_> = items
            .iter()
            .filter(|row| !row["key"].as_str().is_some_and(|key| waiting.contains(key)))
            .collect();
        let actionable = py.json(&actionable)?;
        let passed = if unsafe { (py.0.tuple_size)(args.value) } > 1 {
            py.arguments(&[&actionable, &args.tuple_at(1)?])?
        } else {
            py.arguments(&[&actionable])?
        };
        original.forward_keywords_then(&passed, kwargs, || Ok(()))
    })
}
